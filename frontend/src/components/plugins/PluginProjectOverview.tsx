import { KeyRound, Plus, RefreshCw, ShieldAlert, ShieldX, Star } from 'lucide-react';
import { Button } from '../ui/Button';
import type { McpConfigDisplay, PluginInterface } from '../../types/generated';
import { accessHealth, isAvailableLocally } from './pluginHealth';
import { PluginHealthBadge } from './PluginHealthBadge';
import type { McpPageState } from './useMcpPageState';
import { usePlural } from '../settings/usePlural';

const ACCESS_ORDER: PluginInterface[] = ['mcp', 'api', 'cli'];

/** Summary + lanes for the project picked in the Plugins filter panel
 *  (KT-907): the summary counts what the list shows, so the health of a
 *  project reads here rather than on a per-project tree in the sidebar. */
export function PluginProjectOverview({ state }: { state: McpPageState }) {
  const {
    t, projects, configs, matchingConfigs, selectedProjectId, setSelectedConfigId,
    probeByConfig, probeTestedAtByConfig, driftBySlug, mcpOverview, healthFor,
    syncing, handlePreviewRescan,
    rescanPreview, setRescanPreview, handleApplyRescan,
    checkingAllTokens, handleCheckAllTokens,
    setShowAddMcp, setAddMcpSelected, setAddMcpSearch,
  } = state;
  const tp = usePlural(t);
  const selectedProject = projects.find(project => project.id === selectedProjectId);
  const scopeLabel = selectedProjectId === '__all__'
    ? t('mcp.allProjects')
    : selectedProjectId === '__none__'
      ? t('disc.noProject')
      : selectedProject?.name ?? t('mcp.allProjects');
  // `matchingConfigs` already carries the Project filter (usePluginListState).
  const scopedConfigs = matchingConfigs;
  const healthContext = (config: McpConfigDisplay) => ({
    liveProbe: probeByConfig[config.id],
    liveTestedAt: probeTestedAtByConfig[config.id],
    incomplete: mcpOverview.incomplete_configs.find(item => item.config_id === config.id),
    hasEndpointDrift: (driftBySlug[config.server_id]?.length ?? 0) > 0,
  });
  const states = scopedConfigs.map(healthFor);
  // KT-2355 — a launch nobody approved, or one no program can receive, is
  // loaded nowhere: each has its own group and count.
  const toApprove = scopedConfigs.filter(config => config.launch_review);
  const toFix = scopedConfigs.filter(config => config.env_invalid != null);
  const loaded = scopedConfigs.filter(config => !config.launch_review && config.env_invalid == null);
  const errorCount = scopedConfigs.filter((config, at) => states[at] === 'error' && config.env_invalid == null).length;
  const warningCount = scopedConfigs.filter((config, at) => states[at] === 'warning' && !config.launch_review).length;
  const mcpCount = loaded.filter(config => config.interfaces.includes('mcp')).length;
  const localCount = loaded.filter(isAvailableLocally).length;
  const card = (config: McpConfigDisplay, access: PluginInterface) => {
    const health = accessHealth(config, access, healthContext(config));
    return <button
      type="button"
      className="mcp-access-card"
      data-state={health.state}
      key={config.id}
      onClick={() => setSelectedConfigId(config.id)}
    >
      <span className="mcp-access-card-heading">
        <strong>{config.label}</strong>
        {config.effective_preferred_interface === access && config.interfaces.length > 1 && (
          <span className="mcp-used-access"><Star size={10} />{t('mcp.usedByAgent')}</span>
        )}
      </span>
      <PluginHealthBadge health={health} t={t} />
    </button>;
  };

  return <section className="mcp-project-overview" data-testid="mcp-project-overview">
    <header className="mcp-project-overview-header collection-detail-header">
      <div className="mcp-project-overview-heading">
        <h2>{t('mcp.projectOverviewTitle', scopeLabel)}</h2>
        <div className="mcp-project-summary" aria-label={t('mcp.projectSummary')}>
          <span><strong>{scopedConfigs.length}</strong>{tp('mcp.summary.plugins', scopedConfigs.length)}</span>
          <span><strong>{mcpCount}</strong>{tp('mcp.summary.mcp', mcpCount)}</span>
          <span><strong>{localCount}</strong>{tp('mcp.summary.local', localCount)}</span>
          {toApprove.length > 0 && (
            <span data-state="warning" data-testid="mcp-summary-to-approve"><strong>{toApprove.length}</strong>{t('mcp.summary.toApprove')}</span>
          )}
          {toFix.length > 0 && (
            <span data-state="error" data-testid="mcp-summary-to-fix"><strong>{toFix.length}</strong>{t('mcp.summary.toFix')}</span>
          )}
          <span data-state="error"><strong>{errorCount}</strong>{t('mcp.summary.errors')}</span>
          <span data-state="warning"><strong>{warningCount}</strong>{t('mcp.summary.warnings')}</span>
        </div>
      </div>
      <div className="mcp-project-actions">
        {/* KT-1893 — Test all lives in the list bar; KT-1899 / KT-2262 — Add is this screen's one solid action. */}
        {configs.some(config => config.token_probe) && (
          <Button
            icon={<KeyRound className={checkingAllTokens ? 'spin' : undefined} />}
            disabled={checkingAllTokens}
            onClick={() => void handleCheckAllTokens()}
            data-testid="mcp-check-tokens"
          >
            {t(checkingAllTokens ? 'mcp.tokenCheck.checking' : 'mcp.tokenCheck.checkAll')}
          </Button>
        )}
        <Button
          icon={<RefreshCw className={syncing ? 'spin' : undefined} />}
          disabled={syncing}
          onClick={handlePreviewRescan}
          data-testid="mcp-rescan-preview-button"
        >
          {t('mcp.rescan')}
        </Button>
        <Button
          variant="primary"
          icon={<Plus />}
          onClick={() => { setShowAddMcp(true); setAddMcpSelected(null); setAddMcpSearch(''); }}
          data-testid="mcp-overview-add"
        >
          {t('mcp.addTitle')}
        </Button>
      </div>
    </header>

    {rescanPreview && <div className="mcp-rescan-preview" role="region" aria-label={t('mcp.rescanPreviewTitle')}>
      <strong>{t('mcp.rescanPreviewTitle')}</strong>
      <ul>
        <li>{tp('mcp.rescanCreated', rescanPreview.configs_created)}</li>
        <li>{tp('mcp.rescanMerged', rescanPreview.configs_merged)}</li>
        <li>{tp('mcp.rescanDeleted', rescanPreview.configs_deleted)}</li>
        {rescanPreview.label_clashes.length > 0 && (
          <li>{tp('mcp.rescanLabelClashes', rescanPreview.label_clashes.length, rescanPreview.label_clashes.join(', '))}</li>
        )}
        {rescanPreview.env_invalid.length > 0 && (
          <li data-testid="mcp-rescan-env-invalid">{tp('mcp.rescanEnvInvalid', rescanPreview.env_invalid.length, rescanPreview.env_invalid.join(', '))}</li>
        )}
        <li>{tp('mcp.rescanProjects', rescanPreview.projects_affected)}</li>
      </ul>
      <div className="mcp-rescan-preview-actions">
        <Button disabled={syncing} onClick={handleApplyRescan}>{t('mcp.rescanApply')}</Button>
        <Button variant="ghost" disabled={syncing} onClick={() => setRescanPreview(null)}>{t('mcp.cancel')}</Button>
      </div>
    </div>}

    <div className="mcp-access-lanes">
      {toApprove.length > 0 && <section className="mcp-access-lane mcp-approve-lane" data-access="approve" data-testid="mcp-approve-lane">
        <header>
          <span className="mcp-access-label"><ShieldAlert size={12} aria-hidden="true" /></span>
          <div>
            <h3>{t('mcp.projectLane.approve.title')}</h3>
            <p>{t('mcp.projectLane.approve.hint')}</p>
          </div>
        </header>
        <div className="mcp-access-lane-list">
          {toApprove.map(config => card(config, 'mcp'))}
        </div>
      </section>}
      {toFix.length > 0 && <section className="mcp-access-lane mcp-fix-lane" data-access="fix" data-testid="mcp-fix-lane">
        <header>
          <span className="mcp-access-label"><ShieldX size={12} aria-hidden="true" /></span>
          <div>
            <h3>{t('mcp.projectLane.fix.title')}</h3>
            <p>{t('mcp.projectLane.fix.hint')}</p>
          </div>
        </header>
        <div className="mcp-access-lane-list">
          {toFix.map(config => card(config, 'mcp'))}
        </div>
      </section>}
      {ACCESS_ORDER.map(access => {
        // An MCP launch to approve sits in its own group, not among the loaded ones.
        const laneConfigs = (access === 'mcp' ? loaded : scopedConfigs).filter(config => config.interfaces.includes(access));
        return <section className="mcp-access-lane" key={access} data-access={access}>
          <header>
            <span className="mcp-access-label">{t(`mcp.interface.${access}`)}</span>
            <div>
              <h3>{t(`mcp.projectLane.${access}.title`)}</h3>
              <p>{t(`mcp.projectLane.${access}.hint`)}</p>
            </div>
          </header>
          <div className="mcp-access-lane-list">
            {laneConfigs.map(config => card(config, access))}
            {laneConfigs.length === 0 && <p className="mcp-access-lane-empty">{t('mcp.projectLane.empty')}</p>}
          </div>
        </section>;
      })}
    </div>
  </section>;
}
