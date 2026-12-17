/**
 * Settings > Host MCP discovery card (Phase 1 of inbound/outbound MCP feature).
 *
 * Read-only view of MCPs declared in `~/.claude.json`,
 * `~/.gemini/settings.json`, `~/.codex/config.toml`, and
 * `~/.copilot/mcp-config.json`. Surfaces which entries are managed by
 * Kronn vs. configured externally — no mutations.
 *
 * Phase 2 will add an "Adopt" button that imports an external entry into
 * the Kronn registry. Phase 3 will add the outbound sync (toggle to write
 * Kronn entries back into the home files).
 */
import { useCallback, useEffect, useState } from 'react';
import { mcps as mcpsApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { localizedRefusal } from '../../lib/userError';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import type { DiscoveredHostMcp, HostScope, KronnOwnership } from '../../types/generated';
import { CheckCircle2, Cpu, Eye, RefreshCw, AlertTriangle, FileText, Plus, X } from 'lucide-react';
import { mergedScopeSentence } from '../plugins/mcpPageHelpers';
import { shownEnvKey } from '../plugins/pluginHealth';
import '../../pages/SettingsPage.css';
import { isStrongDeclined } from '../../lib/strongConfirm';

type Translate = (key: string, ...args: (string | number)[]) => string;

interface HostDiscoverySectionProps {
  t: Translate;
}

/** Display label for each scope, used as a section heading. */
function scopeLabel(scope: HostScope, t: Translate): string {
  switch (scope.kind) {
    case 'ClaudeUser':
      return t('hostDiscovery.scope.claudeUser');
    case 'ClaudeLocal':
      return t('hostDiscovery.scope.claudeLocal', scope.value.project_path);
    case 'Gemini':
      return 'Gemini CLI (~/.gemini/settings.json)';
    case 'Codex':
      return 'Codex (~/.codex/config.toml)';
    case 'Copilot':
      return 'Copilot CLI (~/.copilot/mcp-config.json)';
  }
}

/** Stable key for grouping by scope (treats every ClaudeLocal path as its own group). */
function scopeKey(scope: HostScope): string {
  if (scope.kind === 'ClaudeLocal') return `ClaudeLocal:${scope.value.project_path}`;
  return scope.kind;
}

/** Order: top-level Claude → Gemini → Codex → Copilot → per-project Claude (most niche). */
function scopeOrder(scope: HostScope): number {
  switch (scope.kind) {
    case 'ClaudeUser': return 0;
    case 'Gemini': return 1;
    case 'Codex': return 2;
    case 'Copilot': return 3;
    case 'ClaudeLocal': return 4;
  }
}

/** Compact ownership badge with stable colors. */
function OwnershipBadge({ ownership, t }: { ownership: KronnOwnership; t: Translate }) {
  if (ownership.type === 'NotManaged') {
    return (
      <span
        className="badge"
        style={{ background: 'var(--kr-warning-bg, #f59e0b22)', color: 'var(--kr-warning, #b45309)' }}
        title={t('hostDiscovery.externalHint')}
      >
        {t('hostDiscovery.external')}
      </span>
    );
  }
  const tooltip = ownership.type === 'ManagedByMarker'
    ? t('hostDiscovery.markerHint', ownership.config_id)
    : t('hostDiscovery.hashHint', ownership.config_id);
  return (
    <span
      className="badge"
      style={{ background: 'var(--kr-success-bg, #10b98122)', color: 'var(--kr-success, #047857)' }}
      title={tooltip}
    >
      <CheckCircle2 size={12} style={{ verticalAlign: 'text-bottom', marginRight: 4 }} />
      {t('hostDiscovery.managedByKronn')}
    </span>
  );
}

/** Transport summary — single short line. */
function transportSummary(d: DiscoveredHostMcp, tr: Translate): string {
  const t = d.transport;
  if (t === 'ApiOnly') return tr('hostDiscovery.transport.apiOnly');
  if ('Stdio' in t) {
    const args = t.Stdio.args.length > 0 ? ` ${t.Stdio.args.slice(0, 2).join(' ')}${t.Stdio.args.length > 2 ? '…' : ''}` : '';
    return `${t.Stdio.command}${args}`;
  }
  if ('Sse' in t) return `SSE → ${t.Sse.url}`;
  return `HTTP → ${t.Streamable.url}`;
}

export function HostDiscoverySection({ t }: HostDiscoverySectionProps) {
  const { tp } = useT();
  const [entries, setEntries] = useState<DiscoveredHostMcp[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [loadedAt, setLoadedAt] = useState<Date | null>(null);
  const [adoptTarget, setAdoptTarget] = useState<DiscoveredHostMcp | null>(null);
  const [adopting, setAdopting] = useState(false);
  const [adoptError, setAdoptError] = useState<string | null>(null);
  const [adoptNotice, setAdoptNotice] = useState<{ text: string; matched: boolean } | null>(null);

  const adopt = useCallback(async () => {
    if (!adoptTarget) return;
    setAdopting(true);
    setAdoptError(null);
    setAdoptNotice(null);
    try {
      const adopted = await mcpsApi.adoptHost({
        source_file: adoptTarget.source_file,
        scope: adoptTarget.scope,
        name: adoptTarget.name,
      });
      setAdoptTarget(null);
      // Says where it landed: an identical config keeps its own scope, and a
      // project-local entry finds its project only when exactly one Kronn
      // project is at that path (KT-2333).
      const scope = adoptTarget.scope;
      if (adopted.merged_into_existing) {
        setAdoptNotice({
          text: `${t('hostDiscovery.adopt.doneMerged', adopted.label)} ${mergedScopeSentence(t, tp, adopted)}`,
          matched: true,
        });
      } else if (scope.kind !== 'ClaudeLocal') {
        setAdoptNotice({ text: t('hostDiscovery.adopt.done', adopted.label), matched: true });
      } else if (adopted.project_names.length === 1) {
        setAdoptNotice({ text: t('hostDiscovery.adopt.doneLinked', adopted.label, adopted.project_names[0]), matched: true });
      } else {
        setAdoptNotice({ text: t('hostDiscovery.adopt.doneUnmatched', adopted.label, scope.value.project_path), matched: false });
      }
      // Re-scan so the freshly-adopted entry now shows the "Géré par Kronn"
      // badge instead of the "Hors Kronn" + adopt button.
      const data = await mcpsApi.hostDiscovery();
      setEntries(data);
      setLoadedAt(new Date());
    } catch (e: unknown) {
      if (!isStrongDeclined(e)) setAdoptError(localizedRefusal(e, t));
    } finally {
      setAdopting(false);
    }
  }, [adoptTarget, t, tp]);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await mcpsApi.hostDiscovery();
      setEntries(data);
      setLoadedAt(new Date());
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    let active = true;
    mcpsApi.hostDiscovery()
      .then(data => {
        if (!active) return;
        setEntries(data);
        setLoadedAt(new Date());
      })
      .catch(error => {
        if (active) setError(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => { active = false; };
  }, []);

  // Group entries by scope for display
  const groups = new Map<string, { scope: HostScope; items: DiscoveredHostMcp[] }>();
  for (const entry of entries) {
    const key = scopeKey(entry.scope);
    let group = groups.get(key);
    if (!group) {
      group = { scope: entry.scope, items: [] };
      groups.set(key, group);
    }
    group.items.push(entry);
  }
  const sortedGroups = Array.from(groups.values()).sort((a, b) => scopeOrder(a.scope) - scopeOrder(b.scope));

  const totalCount = entries.length;
  const managedCount = entries.filter(e => e.managed_by_kronn.type !== 'NotManaged').length;
  const externalCount = totalCount - managedCount;

  return (
    <div className="set-section">
      <div className="flex-row gap-4 set-section-header-lg">
        <Cpu size={20} />
        <div>
          <h3 style={{ margin: 0 }}>{t('hostDiscovery.title')}</h3>
          <p className="text-muted" style={{ margin: '4px 0 0 0', fontSize: '0.85em' }}>
            {t('hostDiscovery.intro')}
          </p>
        </div>
        <IconButton
          size="sm"
          variant="neutral"
          label={t('hostDiscovery.rescan')}
          icon={<RefreshCw size={14} className={loading ? 'spin' : ''} />}
          onClick={refresh}
          disabled={loading}
          style={{ marginLeft: 'auto' }}
        />
      </div>

      {error && (
        <div className="alert alert-warning" style={{ marginTop: 12 }}>
          <AlertTriangle size={14} />
          <span>{error}</span>
        </div>
      )}

      {adoptNotice && (
        <div
          role="status"
          data-testid="host-adopt-notice"
          className={adoptNotice.matched ? 'alert' : 'alert alert-warning'}
          style={{ marginTop: 12, display: 'flex', gap: 8, alignItems: 'flex-start' }}
        >
          {adoptNotice.matched
            ? <CheckCircle2 size={14} style={{ flexShrink: 0, marginTop: 2 }} />
            : <AlertTriangle size={14} style={{ flexShrink: 0, marginTop: 2 }} />}
          <span>{adoptNotice.text}</span>
        </div>
      )}

      {!error && loadedAt && (
        <div className="text-muted" style={{ fontSize: '0.85em', marginTop: 8 }}>
          {tp('hostDiscovery.count', totalCount)}
          {totalCount > 0 && (
            <> — <strong>{managedCount}</strong> {tp('hostDiscovery.managedLabel', managedCount)}{t('hostDiscovery.breakdownSeparator')}<strong>{externalCount}</strong> {tp('hostDiscovery.externalLabel', externalCount)}</>
          )}
        </div>
      )}

      {!loading && entries.length === 0 && !error && (
        <div className="text-muted" style={{ marginTop: 12, padding: 12, border: '1px dashed var(--kr-border, #ccc)', borderRadius: 4 }}>
          {t('hostDiscovery.empty')}
        </div>
      )}

      {sortedGroups.map(group => (
        <div key={scopeKey(group.scope)} style={{ marginTop: 16 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 8 }}>
            <FileText size={14} className="text-muted" />
            <strong style={{ fontSize: '0.95em' }}>{scopeLabel(group.scope, t)}</strong>
            <span className="badge" style={{ marginLeft: 'auto' }}>{group.items.length}</span>
          </div>
          <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: '0.9em' }}>
            <thead>
              <tr style={{ borderBottom: '1px solid var(--kr-border, #ccc)' }}>
                <th style={{ textAlign: 'left', padding: '6px 8px', fontWeight: 500, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.col.name')}</th>
                <th style={{ textAlign: 'left', padding: '6px 8px', fontWeight: 500, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.col.transport')}</th>
                <th style={{ textAlign: 'left', padding: '6px 8px', fontWeight: 500, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.col.envKeys')}</th>
                <th style={{ textAlign: 'left', padding: '6px 8px', fontWeight: 500, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.col.status')}</th>
                <th style={{ textAlign: 'left', padding: '6px 8px', fontWeight: 500, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.col.action')}</th>
              </tr>
            </thead>
            <tbody>
              {group.items.map((entry, i) => (
                <tr key={`${scopeKey(entry.scope)}-${entry.name}-${i}`} style={{ borderBottom: '1px solid var(--kr-border-subtle, #eee)' }}>
                  <td style={{ padding: '6px 8px', fontWeight: 500 }}>{entry.name}</td>
                  <td style={{ padding: '6px 8px', fontFamily: 'var(--kr-font-mono, monospace)', fontSize: '0.85em', color: 'var(--kr-text-muted)' }}>
                    {transportSummary(entry, t)}
                  </td>
                  <td style={{ padding: '6px 8px', fontSize: '0.85em' }}>
                    {entry.env_keys.length === 0 ? (
                      <span className="text-muted">—</span>
                    ) : (
                      <span title={entry.env_keys.map(shownEnvKey).join(', ')}>
                        <Eye size={11} style={{ verticalAlign: 'text-bottom', marginRight: 4 }} />
                        {tp('hostDiscovery.envKeys', entry.env_keys.length)}
                      </span>
                    )}
                  </td>
                  <td style={{ padding: '6px 8px' }}>
                    <OwnershipBadge ownership={entry.managed_by_kronn} t={t} />
                  </td>
                  <td style={{ padding: '6px 8px' }}>
                    {entry.managed_by_kronn.type === 'NotManaged' && (
                      <Button
                        size="sm"
                        icon={<Plus size={11} />}
                        onClick={() => { setAdoptError(null); setAdoptTarget(entry); }}
                        title={t('hostDiscovery.importHint')}
                      >
                        {t('hostDiscovery.import')}
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ))}

      {adoptTarget && (
        <AdoptModal
          t={t}
          entry={adoptTarget}
          onConfirm={adopt}
          onCancel={() => { setAdoptTarget(null); setAdoptError(null); }}
          loading={adopting}
          error={adoptError}
        />
      )}
    </div>
  );
}

interface AdoptModalProps {
  t: Translate;
  entry: DiscoveredHostMcp;
  onConfirm: () => void;
  onCancel: () => void;
  loading: boolean;
  error: string | null;
}

/**
 * Confirmation modal — preview of the future McpConfig in plain language.
 * UX#5: avoid jargon (host_sync=GlobalOnly), show the transport + source
 * scope, and offer a fold-out "Détails techniques" for those who want
 * the raw shape.
 */
function AdoptModal({ t, entry, onConfirm, onCancel, loading, error }: AdoptModalProps) {
  const [showTech, setShowTech] = useState(false);
  // The scope the backend gives it: in no CLI file, at most the one project of
  // a project-local entry (KT-2333).
  const localPath = entry.scope.kind === 'ClaudeLocal' ? entry.scope.value.project_path : null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      style={{
        position: 'fixed', inset: 0, background: 'rgba(0,0,0,0.5)',
        display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 'var(--kr-z-modal)',
      }}
      onClick={onCancel}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        style={{
          background: 'var(--kr-bg, #fff)', borderRadius: 8, padding: 24,
          maxWidth: 560, width: '90%', maxHeight: '85vh', overflow: 'auto',
          boxShadow: '0 8px 32px rgba(0,0,0,0.3)',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 16 }}>
          <h3 style={{ margin: 0 }}>{t('hostDiscovery.adopt.title', entry.name)}</h3>
          <IconButton size="sm" label={t('hostDiscovery.adopt.cancel')} icon={<X size={16} />} onClick={onCancel} disabled={loading} />
        </div>

        {/* Plain-language preview */}
        <div style={{ background: 'var(--kr-info-bg, rgba(96, 165, 250, 0.06))', padding: 14, borderRadius: 6, marginBottom: 16, fontSize: '0.9em', lineHeight: 1.55 }}>
          <strong>{t('hostDiscovery.adopt.willHappen')}</strong>
          <ul style={{ margin: '8px 0 0 20px', padding: 0 }}>
            <li>{t('hostDiscovery.adopt.step1', entry.name)}</li>
            <li>{t('hostDiscovery.adopt.step2')}</li>
            <li>{t('hostDiscovery.adopt.step3')}</li>
            <li>{t('hostDiscovery.adopt.step4', entry.source_file)}</li>
          </ul>
        </div>

        {/* Visual preview of the future config */}
        <div style={{ marginBottom: 12 }}>
          <strong style={{ fontSize: '0.9em' }}>{t('hostDiscovery.adopt.preview')}</strong>
          <table style={{ width: '100%', fontSize: '0.85em', marginTop: 6, borderCollapse: 'collapse', overflowWrap: 'anywhere' }}>
            <tbody>
              <tr>
                <td style={{ padding: 4, color: 'var(--kr-text-muted)', width: 110 }}>{t('hostDiscovery.adopt.source')}</td>
                <td style={{ padding: 4 }}>{scopeLabel(entry.scope, t)}</td>
              </tr>
              <tr>
                <td style={{ padding: 4, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.col.transport')}</td>
                <td style={{ padding: 4, fontFamily: 'monospace', fontSize: '0.85em' }}>{transportSummary(entry, t)}</td>
              </tr>
              {entry.env_keys.length > 0 && (
                <tr>
                  <td style={{ padding: 4, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.adopt.variables')}</td>
                  <td style={{ padding: 4 }}>
                    {entry.env_keys.map(shownEnvKey).join(', ')}
                    <span className="text-muted" style={{ marginLeft: 6, fontSize: '0.85em' }}>
                      {t('hostDiscovery.adopt.valuesCopied')}
                    </span>
                  </td>
                </tr>
              )}
              <tr>
                <td style={{ padding: 4, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.adopt.cliScope')}</td>
                <td style={{ padding: 4 }}>{t('hostDiscovery.adopt.cliScopeKronnOnly')}</td>
              </tr>
              <tr>
                <td style={{ padding: 4, color: 'var(--kr-text-muted)' }}>{t('hostDiscovery.adopt.linkedProjects')}</td>
                <td style={{ padding: 4 }} data-testid="host-adopt-projects">
                  {localPath === null
                    ? <span className="text-muted">{t('hostDiscovery.adopt.noProject')}</span>
                    : t('hostDiscovery.adopt.localProject', localPath)}
                </td>
              </tr>
              <tr>
                <td style={{ padding: 4, color: 'var(--kr-text-muted)' }}>{t('mcp.general')}</td>
                <td style={{ padding: 4 }}>{t('hostDiscovery.adopt.generalOff')}</td>
              </tr>
            </tbody>
          </table>
        </div>

        {/* Technical details — opt-in */}
        <button
          type="button"
          onClick={() => setShowTech(s => !s)}
          style={{
            all: 'unset', cursor: 'pointer', fontSize: '0.8em',
            color: 'var(--kr-text-muted)', marginBottom: 12,
          }}
        >
          {showTech ? '▾' : '▸'} {t('hostDiscovery.adopt.technical')}
        </button>
        {showTech && (
          <pre style={{
            background: 'var(--kr-bg-code)',
            color: 'var(--kr-text-on-dark)',
            padding: 10, borderRadius: 4, fontSize: '0.78em',
            margin: '0 0 12px 0', overflow: 'auto',
          }}>{`McpConfig {
  source: ${entry.managed_by_kronn.type === 'NotManaged' ? 'HostImported' : 'Registry'},
  host_sync: None,
  is_global: false,
  include_general: false,
  project_ids: [${localPath === null ? '' : `/* ${localPath} */`}],
  env_keys: [${entry.env_keys.map(k => `"${shownEnvKey(k)}"`).join(', ')}],
}`}</pre>
        )}

        {error && (
          <div className="alert alert-warning" style={{ marginBottom: 12 }}>
            <AlertTriangle size={14} />
            <span>{error}</span>
          </div>
        )}

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <Button onClick={onCancel} disabled={loading}>{t('hostDiscovery.adopt.cancel')}</Button>
          <Button variant="primary" onClick={onConfirm} disabled={loading} data-testid="host-adopt-confirm">
            {loading ? t('hostDiscovery.adopt.importing') : t('hostDiscovery.import')}
          </Button>
        </div>
      </div>
    </div>
  );
}
