import { X, FileText } from 'lucide-react';
import { Button } from '../components/ui/Button';
import { IconButton } from '../components/ui/IconButton';
import { RecoveryRestorePanel } from '../components/RecoveryRestorePanel';
import { PluginPortabilityModal } from '../components/PluginPortabilityModal';
import { AddPluginModal } from '../components/plugins/AddPluginModal';
import { PluginCollectionView } from '../components/plugins/PluginCollectionView';
import { useMcpPageState, type McpPageProps } from '../components/plugins/useMcpPageState';
import './McpPage.css';
import { useDirtyForm } from '../hooks/useDirtyForm';
import { useT } from '../lib/I18nContext';

export function McpPage(props: McpPageProps) {
  const { tp } = useT();
  const state = useMcpPageState(props);
  const {
    t, toast, ToastContainer,
    portabilityMode, setPortabilityMode, configs, projects, refetchMcps,
    mcpOverview, mcpRegistry, setSelectedConfigId,
    contextEditor, setContextEditor, contextSaving, handleSaveContext,
  } = state;

  const contextForm = useDirtyForm({
    current: contextEditor?.content ?? null,
    enabled: contextEditor !== null,
    save: contextSaving ? undefined : handleSaveContext,
  });
  const closeContext = () => contextForm.guard(() => setContextEditor(null));

  return (
    <div className="mcp-page">
      {contextForm.dialog}
      <ToastContainer />
      {portabilityMode && (
        <PluginPortabilityModal
          mode={portabilityMode}
          configs={configs}
          registry={mcpRegistry}
          projects={projects}
          onClose={() => setPortabilityMode(null)}
          onImported={() => {
            refetchMcps();
          }}
        />
      )}

      {mcpOverview.internal_bridge_missing && (
        <div className="mcp-warning-banner" role="status" data-testid="mcp-missing-bridge">
          <div className="mcp-warning-banner-title">{t('mcp.missingBridge.title')}</div>
          <p className="mcp-warning-banner-hint">{t('mcp.missingBridge.hint')}</p>
        </div>
      )}

      {/* Incomplete-config warning banner. Lists the MCPs whose env_keys
          are declared but values are missing/empty — those would fail
          handshake at agent boot and slow down every Kronn-spawned run.
          The scanner already SKIPS them in project-level config files;
          this banner tells the operator which plugins to fix. Click on
          a row to jump to the config detail. */}
      {(mcpOverview.incomplete_configs ?? []).length > 0 && (
        <div className="mcp-warning-banner" data-testid="mcp-incomplete-banner">
          <div className="mcp-warning-banner-title">
            ⚠ {tp('mcp.incomplete.title', (mcpOverview.incomplete_configs ?? []).length)}
          </div>
          <p className="mcp-warning-banner-hint">{t('mcp.incomplete.hint')}</p>
          <ul className="mcp-warning-banner-list">
            {(mcpOverview.incomplete_configs ?? []).map(ic => (
              <li key={ic.config_id}>
                <button
                  type="button"
                  className="mcp-warning-banner-item"
                  onClick={() => setSelectedConfigId(ic.config_id)}
                >
                  <strong>{ic.label}</strong>
                  <span className="mcp-warning-banner-server"> · {ic.server_name}</span>
                  <span className="mcp-warning-banner-reason"> — {ic.reason}</span>
                  {ic.missing_keys.length > 0 && (
                    <code className="mcp-warning-banner-keys">{ic.missing_keys.join(', ')}</code>
                  )}
                </button>
              </li>
            ))}
          </ul>
          {/* P2 — when the cause is a changed encryption key (secrets
              unreadable), the recovery passphrase can restore the original
              key in one step instead of re-entering every token. */}
          <RecoveryRestorePanel toast={toast} t={t} onRestored={refetchMcps} />
        </div>
      )}

      {/* KT-2333 — a name two plugins share is written nowhere they meet. */}
      {(mcpOverview.name_clashes ?? []).length > 0 && (
        <div className="mcp-warning-banner" data-testid="mcp-name-clash-banner">
          <div className="mcp-warning-banner-title">
            ⚠ {tp('mcp.nameClash.title', (mcpOverview.name_clashes ?? []).length)}
          </div>
          <p className="mcp-warning-banner-hint">{t('mcp.nameClash.hint')}</p>
          <ul className="mcp-warning-banner-list">
            {(mcpOverview.name_clashes ?? []).map(clash => (
              <li key={clash.label}>
                <button
                  type="button"
                  className="mcp-warning-banner-item"
                  onClick={() => setSelectedConfigId(clash.config_ids[0] ?? null)}
                >
                  <strong>{clash.label}</strong>
                  <span className="mcp-warning-banner-reason"> — {t('mcp.nameClash.where', [
                    ...clash.project_names,
                    ...(clash.general ? [t('mcp.nameClash.general')] : []),
                    ...(clash.local_clis ? [t('mcp.nameClash.localClis')] : []),
                  ].join(', '))}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}

      <AddPluginModal state={state} />

      {/* ── Installed plugins grid (detail expands inline) ── */}
      <PluginCollectionView state={state} loadState={props.loadState} />

      {/* ── MCP Context Editor Modal ── */}
      {contextEditor && (
        <div className="mcp-modal-overlay" onClick={closeContext}>
          <div
            className="mcp-modal"
            onClick={e => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-labelledby="context-editor-title"
            onKeyDown={e => { if (e.key === 'Escape') closeContext(); }}
            {...contextForm.track}
          >
            <div className="flex-between">
              <div>
                <h3 id="context-editor-title" className="mcp-modal-title">
                  <FileText size={14} className="text-accent" style={{ marginRight: 6 }} />
                  {t('mcp.contextTitle', contextEditor.slug.replace(/-/g, ' '))}
                </h3>
                <p className="mcp-modal-subtitle">
                  {t('mcp.contextInfo', contextEditor.projectName, contextEditor.slug)}
                </p>
              </div>
              <IconButton size="sm" label={t('common.close')} icon={<X size={14} />} onClick={closeContext} />
            </div>

            <textarea
              aria-label={t('mcp.contextForAgent')}
              className="input mcp-modal-textarea"
              value={contextEditor.content}
              onChange={e => setContextEditor(prev => prev ? { ...prev, content: e.target.value } : null)}
              placeholder={t('mcp.contextPlaceholder')}
            />

            <div className="flex-row gap-4" style={{ justifyContent: 'flex-end' }}>
              <Button onClick={closeContext}>{t('mcp.cancel')}</Button>
              <Button variant="primary" onClick={() => void contextForm.hold(handleSaveContext)} disabled={contextSaving}>
                {contextSaving ? t('mcp.saving') : t('mcp.save')}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
