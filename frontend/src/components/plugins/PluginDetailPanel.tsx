import { useEffect, useRef, useState } from 'react';
import {
  Puzzle, Pencil, X, Trash2, Info, Plug, Check, Minus, RefreshCw,
  Sparkles, Key, Terminal, ExternalLink, Save, Eye, FileText, Download, LayoutGrid, ShieldCheck,
} from 'lucide-react';
import { CopyIdPill } from '../CopyIdPill';
import { Button } from '../ui/Button';
import { DetailHeader } from '../ui/DetailHeader';
import { IconButton } from '../ui/IconButton';
import type { MenuItem } from '../ui/Menu';
import { StatusBadge } from '../ui/StatusBadge';
import type { StatusTone } from '../ui/statusTones';
import { useConfirm } from '../ui/useConfirm';
import type { McpConfigDisplay, PluginInterface } from '../../types/generated';
import { pluginCredentialKeys } from '../../lib/pluginCredentials';
import { PluginCredentialHelp } from './PluginCredentialHelp';
import { CustomApiForm } from './CustomApiForm';
import { PluginScopeEditor } from './PluginScopeEditor';
import { PluginAccessPolicyEditor } from './PluginAccessPolicyEditor';
import { catalogueDescription, slugify } from './mcpPageHelpers';
import { accessHealth, diagnosticLabel, isInvalidEnvKey, latestStoredProbes, runtimeInstallHint, shownEnvKey } from './pluginHealth';
import { PluginHealthBadge } from './PluginHealthBadge';
import { TokenRefusedNotice } from './TokenRefusedNotice';
import { EnvInvalidNotice, LaunchApprovalNotice, TestAction } from './LaunchReview';
import { TokenCheckStatus } from './TokenCheckStatus';
import { ScanUnavailablePanel, SecurityScanPanel } from '../security/SecurityScanPanel';
import type { McpPageState } from './useMcpPageState';
import { usePlural } from '../settings/usePlural';
import { useDirtyForm } from '../../hooks/useDirtyForm';
import { useT } from '../../lib/I18nContext';

/**
 * Plugin detail/edit side panel — the "fiche" for one installed config.
 * Rendered inline by `PluginCollectionView`'s `renderDetail` slot.
 * Extracted verbatim from the pre-KT-830 `McpPage` render (the `detail`
 * branch of `renderPlugin`); the `card` (list-row) branch was dead code
 * (only ever called with `renderDetail=true`) and was dropped, not moved.
 */
export function PluginDetailPanel({ cfg, state }: { cfg: McpConfigDisplay; state: McpPageState }) {
  const {
    t, projects, mcpOverview, mcpRegistry,
    probingConfigId, handleProbeConfig, securityByConfig, driftBySlug,
    checkingTokenId, handleCheckToken, approvingLaunchId, handleApproveLaunch,
    handleSetPreferredInterface,
    editingLabelId, editingLabelText, setEditingLabelId, setEditingLabelText, handleSaveLabel,
    editingCustomServerId,
    setEditingCustomServerId, setEditingCustomConfigId, setEditingCustomOriginalScope,
    setCustomName, setCustomBaseUrl, setCustomDescription, setCustomDocsUrl,
    setCustomFields, setReplacingFields, setCustomEndpoints, setCustomHeaders, setCustomTestEndpoint, setCustomAuth,
    setAddMcpGlobal, setAddMcpIncludeGeneral, setAddMcpProjectIds,
    handleDeleteMcpConfig, setSelectedConfigId, setPortabilityMode,
    editingEnvId, setEditingEnvId, editingEnv, setEditingEnv, editingEnvLoading, editingEnvError, visibleFields, setVisibleFields,
    handleStartEditSecrets, handleSaveSecrets, toggleFieldVisibility,
    handleToggleConfigGlobal, handleToggleConfigGeneral, handleToggleConfigProject, handleSetHostSync,
    handleSaveAccessPolicy,
    handleOpenContext, healthFor, healthContextFor,
  } = state;
  const tp = usePlural(t);
  const { locale } = useT();
  const [activeTab, setActiveTab] = useState<'status' | 'access' | 'credentials' | 'advanced'>('status');
  const fixingEnv = useRef(false);
  const { confirm, dialog: confirmDialog } = useConfirm();
  // KT-2355 — « Corriger la variable » lands on the variable, once its field shows.
  useEffect(() => {
    if (!fixingEnv.current || editingEnvId !== cfg.id || activeTab !== 'credentials') return;
    fixingEnv.current = false;
    document.querySelector<HTMLElement>('[data-env-invalid="true"] input')?.focus();
  }, [editingEnvId, cfg.id, activeTab]);

  // KT-828 — `effective_kind` is computed once server-side so it can't
  // drift from what the agent actually uses; hides host-sync UI on
  // API-only plugins (they're injected into prompts, never written to
  // ~/.claude.json & co — showing a "Sync CLI" toggle on them was a UX bug).
  const cfgServer = mcpOverview.servers.find(s => s.id === cfg.server_id);
  const cfgKind = cfg.effective_kind;
  const supportsHostSync = cfgKind !== 'api';
  const launchReview = cfg.launch_review;

  const def = mcpRegistry.find(m => m.id === cfg.server_id);
  const isEditingLabel = editingLabelId === cfg.id;
  // Refonte 2b — this plugin's spec+credentials are being edited
  // IN the modal (body swaps to the hoisted customApiForm).
  const isEditingThisCustom = editingCustomServerId === cfg.server_id;
  // Closing the modal (backdrop / X) always cancels an in-flight
  // edit so stale form state can't leak into the next open.
  const closePluginModal = () => setSelectedConfigId(null);
  const secretsForm = useDirtyForm({
    current: editingEnv,
    enabled: editingEnvId === cfg.id,
    save: editingEnvLoading ? undefined : handleSaveSecrets,
  });
  const serverIncomp = mcpOverview.incompatibilities.filter(i => i.server_id === cfg.server_id);
  const security = securityByConfig[cfg.id];
  const isProbing = probingConfigId === cfg.id;
  // KT-828 — both computed once server-side (`registry::
  // available_plugin_interfaces` / the `preferred_interface` clamp).
  const availableInterfaces: PluginInterface[] = cfg.interfaces;
  const effectivePreferredInterface = cfg.effective_preferred_interface;
  const endpointDrifts = driftBySlug[cfg.server_id] ?? [];
  const accessHealthContext = healthContextFor(cfg);
  const { liveProbe: probeResult } = accessHealthContext;
  // After a reload only the stored result of each access is left: show it dated.
  const shownChecks = probeResult
    ? probeResult.checks.map(check => ({
      id: check.id, label: check.label, ok: check.ok, required: check.required,
      code: check.code, missingTool: check.missing_tool, testedAt: null as string | null,
    }))
    : latestStoredProbes(cfg).map(probe => ({
      id: probe.access, label: probe.access, ok: probe.ok, required: true,
      code: probe.code, missingTool: probe.missing_tool, testedAt: probe.tested_at as string | null,
    }));

  // 0.8.6 (#29) — open the edit form pre-filled with the
  // current Custom plugin's spec. Shared between the Edit
  // button (header) and the autodiscovery banner (body)
  // that surfaces on plugins with empty endpoints.
  const openEditCustomPlugin = async () => {
    if (!cfgServer?.api_spec) return;
    const spec = cfgServer.api_spec;
    setEditingCustomServerId(cfg.server_id);
    setEditingCustomConfigId(cfg.id);
    // KT-831 — the scope block used to live outside this form and stayed
    // untouched while editing; now it's part of the same form, so it must
    // be seeded from the actual config instead of the Add flow's `false`/
    // `[]` defaults (that was the "ni initialisée ni envoyée" bug: the
    // Global checkbox always opened unchecked regardless of the real
    // scope, and toggling it did nothing on save).
    setAddMcpGlobal(cfg.is_global);
    setAddMcpIncludeGeneral(cfg.include_general);
    setAddMcpProjectIds(cfg.project_ids);
    setEditingCustomOriginalScope({
      isGlobal: cfg.is_global,
      includeGeneral: cfg.include_general,
      projectIds: cfg.project_ids,
    });
    setCustomName(cfgServer.name);
    setCustomBaseUrl(spec.base_url);
    setCustomDescription(cfgServer.description);
    setCustomDocsUrl(spec.docs_url ?? '');
    // 2026-06-09 — never pre-fill secret values (a masked
    // `revealSecrets` pre-fill can't round-trip into a real key
    // → the desync bug). Instead, mark fields whose env_key is
    // already stored in THIS config: they render as a read-only
    // masked "🔒 enregistrée + Remplacer" affordance (see render),
    // so the user always sees a key exists and an empty field
    // never looks like a wipe. value:'' = "keep unless replaced".
    const ck = spec.config_keys ?? [];
    const storedKeys = new Set(cfg.env_keys ?? []);
    setCustomFields(
      ck.length > 0
        ? ck.map(k => ({ label: k.label, value: '', stored: storedKeys.has(k.env_key) }))
        : [{ label: '', value: '' }],
    );
    setReplacingFields(new Set());
    setCustomEndpoints(spec.endpoints ?? []);
    setCustomHeaders(spec.default_headers ?? []);
    setCustomTestEndpoint(spec.test_endpoint ?? null);
    setCustomAuth(spec.auth ?? 'None');
    // Refonte 2b (2026-06-10) — the edit form renders IN-PLACE
    // inside this modal (see mcp-detail-body below). No more
    // jumping to the top Add panel + scroll-to-top: the modal
    // stays open, the body swaps view → form.
  };

  // 0.8.6 (#29) — surface a banner on legacy Custom plugins
  // (created before 0.8.6, OR after but with no endpoints
  // declared yet) prompting the user to ask the AI helper
  // to fill them. Detection : the plugin's `server_id`
  // starts with `custom-` AND the api_spec has zero
  // declared endpoints. Banner CTA reuses
  // `openEditCustomPlugin` so the AI helper is one click
  // away (cf. [[project_endpoints_autodiscovery_0_8_6]]).
  const isLegacyCustomNoEndpoints =
    cfg.server_id.startsWith('custom-')
    && cfgServer?.api_spec
    && (cfgServer.api_spec.endpoints?.length ?? 0) === 0;

  const health = healthFor(cfg);
  // KT-2355 — a test of an invalid or unapproved launch would be refused: each « Tester » says why.
  const envInvalid = cfg.env_invalid != null;
  const testBlocked = envInvalid || Boolean(launchReview);
  const testBlockedReason = t(envInvalid ? 'mcp.envInvalid.fixFirst' : 'mcp.launchApproval.approveFirst');
  const fixEnv = () => {
    // A custom plugin's variables are edited in its own form only.
    if (cfg.server_id.startsWith('custom-') && cfgServer?.api_spec) {
      void openEditCustomPlugin();
      return;
    }
    setActiveTab('credentials');
    fixingEnv.current = true;
    if (editingEnvId !== cfg.id) void handleStartEditSecrets(cfg.id);
  };
  const removeEnvKey = (key: string) => setEditingEnv(prev => {
    const next = { ...prev };
    delete next[key];
    return next;
  });
  const probeButton = (
    <Button
      variant={testBlocked ? 'neutral' : 'primary'}
      icon={<RefreshCw size={14} className={isProbing ? 'spin' : undefined} />}
      onClick={() => handleProbeConfig(cfg.id)}
      disabled={isProbing || testBlocked}
      title={envInvalid ? t('mcp.envInvalid.testRefused') : launchReview ? t('mcp.launchApproval.testRefused') : undefined}
      aria-describedby={testBlocked ? 'mcp-test-blocked-header' : undefined}
      data-testid="mcp-header-probe"
    >
      {t(isProbing ? 'mcp.probing' : 'mcp.runProbe')}
    </Button>
  );
  const startRename = () => { setEditingLabelId(cfg.id); setEditingLabelText(cfg.label); };
  const deletePlugin = async () => {
    const ok = await confirm({
      title: t('mcp.deleteConfigConfirm', cfg.label),
      message: t('mcp.deleteDangerHint'),
      confirmLabel: t('mcp.deleteDefinitely'),
      cancelLabel: t('mcp.cancel'),
    });
    if (ok && await handleDeleteMcpConfig(cfg.id)) setSelectedConfigId(null);
  };
  const menuItems: MenuItem[] = [
    ...(cfgServer?.api_spec ? [{ id: 'check-token', label: t('mcp.tokenCheck.check'), icon: <Key size={14} />, onSelect: () => void handleCheckToken(cfg.id) }] : []),
    { id: 'rename', label: t('mcp.rename'), icon: <Pencil size={14} />, onSelect: startRename },
    { id: 'overview', label: t('mcp.showOverview'), icon: <LayoutGrid size={14} />, onSelect: closePluginModal },
  ];

  return (
    <section
      key={`detail-${cfg.id}`}
      className="mcp-detail-inline"
      aria-label={cfg.label}
      data-testid="mcp-plugin-detail"
    >
      {confirmDialog}
      <DetailHeader
        className="collection-detail-header"
        icon={<Puzzle size={18} />}
        title={isEditingLabel ? (
          <input className="input mcp-detail-name-input" aria-label={t('mcp.rename')} value={editingLabelText} onChange={e => setEditingLabelText(e.target.value)} onBlur={() => handleSaveLabel(cfg.id)} onKeyDown={e => { if (e.key === 'Enter') handleSaveLabel(cfg.id); if (e.key === 'Escape') { e.preventDefault(); setEditingLabelId(null); } }} autoFocus />
        ) : (
          // A click on the name still renames it; the menu's Rename is the keyboard way.
          <span className="mcp-detail-name" onClick={startRename}>{cfg.label}</span>
        )}
        idChip={<CopyIdPill id={cfg.id} />}
        status={<>
          {cfg.env_invalid != null
            ? <StatusBadge tone="danger">{t('mcp.envInvalid.status')}</StatusBadge>
            : launchReview
              ? <StatusBadge tone="warning">{t('mcp.launchApproval.title')}</StatusBadge>
              : <StatusBadge tone={HEALTH_TONE[health]}>{t(`mcp.health.${health}`)}</StatusBadge>}
          {def && <StatusBadge tone="neutral">{def.official ? t('mcp.official') : t('mcp.community')} — {def.publisher}</StatusBadge>}
        </>}
        description={(def?.description || serverIncomp.length > 0) && <>
          {def?.description && <span className="mcp-detail-desc">{catalogueDescription(t, def)}</span>}
          {serverIncomp.length > 0 && <span className="mcp-server-incompat">{serverIncomp.map(i => `⚠ ${i.agent}: ${i.reason}`).join(' · ')}</span>}
        </>}
        // While the spec is edited in place the form holds Save and Back: no header action.
        // KT-2355 — an invalid variable is corrected first, an unapproved launch approved; a test would be refused.
        primaryAction={!isEditingThisCustom && (envInvalid ? (
          <Button variant="primary" icon={<Key size={14} />} onClick={fixEnv} data-testid="mcp-header-fix-env">
            {t('mcp.envInvalid.fix')}
          </Button>
        ) : launchReview ? (
          <Button variant="primary" icon={<ShieldCheck size={14} />} onClick={() => void handleApproveLaunch(cfg.id, launchReview.digest)} disabled={approvingLaunchId === cfg.id} data-testid="mcp-header-approve">
            {t('mcp.launchApproval.approve')}
          </Button>
        ) : probeButton)}
        secondaryActions={[
          !isEditingThisCustom && testBlocked && (
            <TestAction button={probeButton} reasonId="mcp-test-blocked-header" blocked={testBlocked} reason={testBlockedReason} />
          ),
          !isEditingThisCustom && cfg.server_id.startsWith('custom-') && cfgServer?.api_spec && (
            <Button icon={<Pencil size={14} />} onClick={openEditCustomPlugin}>{t('mcp.custom.editSpec')}</Button>
          ),
        ]}
        menu={isEditingThisCustom ? undefined : {
          items: menuItems,
          destructiveItem: { id: 'delete', label: t('mcp.deleteConfig'), icon: <Trash2 size={14} />, onSelect: () => void deletePlugin() },
          triggerTestId: 'mcp-detail-menu',
        }}
        onClose={closePluginModal}
      />
      {!isEditingThisCustom && <div className="mcp-detail-tabs" role="tablist" aria-label={t('mcp.detailTabs')}>
        {(['status', 'access', 'credentials', 'advanced'] as const).map(tab => <button
          type="button"
          role="tab"
          key={tab}
          aria-selected={activeTab === tab}
          onClick={() => setActiveTab(tab)}
        >{t(`mcp.tab.${tab}`)}</button>)}
      </div>}
      {secretsForm.dialog}
      {isEditingThisCustom && state.addForm.dialog}
      <div className="mcp-detail-body" data-active-tab={activeTab} {...(isEditingThisCustom ? state.addForm.track : secretsForm.track)}>
        {/* Refonte 2b — EDIT mode renders the hoisted custom
            form IN PLACE of the view body. ISO with MCP env
            editing: everything happens here, no jump to the
            top Add panel, no scroll. */}
        {isEditingThisCustom ? <CustomApiForm state={state} /> : (<>
        {cfg.env_invalid != null && <EnvInvalidNotice name={cfg.env_invalid} t={t} />}
        {launchReview && (
          <LaunchApprovalNotice review={launchReview} t={t} />
        )}
        {cfg.auth_failure && (
          <TokenRefusedNotice
            failure={cfg.auth_failure}
            t={t}
            onUpdate={() => {
              setActiveTab('credentials');
              if (editingEnvId !== cfg.id) void handleStartEditSecrets(cfg.id);
            }}
          />
        )}
        {cfg.server_id && cfgServer?.api_spec && (
          <TokenCheckStatus
            cfg={cfg}
            t={t}
            checking={checkingTokenId === cfg.id}
            onCheck={() => void handleCheckToken(cfg.id)}
          />
        )}
        {cfg.registry_drift && (
          <div className="mcp-registry-drift" role="status" data-testid="mcp-registry-drift" data-detail-tab="status">
            <Info size={16} aria-hidden="true" />
            <div>
              <strong>
                {t(cfg.registry_drift.orphaned ? 'mcp.registryOrphanTitle' : 'mcp.registryDriftTitle')}
              </strong>
              <p>
                {cfg.registry_drift.orphaned
                  ? t('mcp.registryOrphanBody', cfg.server_id, cfg.registry_drift.replacement_server_id ?? t('mcp.registryNoReplacement'))
                  : t('mcp.registryDriftBody')}
              </p>
              <dl>
                <div>
                  <dt>{t('mcp.registryStoredKeys')}</dt>
                  <dd>{cfg.registry_drift.stored_env_keys.map(shownEnvKey).join(', ') || '—'}</dd>
                </div>
                <div>
                  <dt>{t('mcp.registryExpectedKeys')}</dt>
                  <dd>{cfg.registry_drift.expected_env_keys.join(', ') || '—'}</dd>
                </div>
              </dl>
              <small>{t('mcp.registryNoSilentRemap')}</small>
            </div>
          </div>
        )}
        <section className="mcp-detail-section mcp-interface-section" data-detail-tab="access">
          <h3 className="mcp-detail-section-title">
            <Plug size={12} /> {t('mcp.interfaces')}
          </h3>
          <p className="mcp-interface-hint">{t('mcp.interfacesHint')}</p>
          <div className="mcp-interface-availability" aria-label={t('mcp.availableInterfaces')}>
            {(['api', 'mcp', 'cli'] as PluginInterface[]).map(pluginInterface => {
              const available = availableInterfaces.includes(pluginInterface);
              return (
                <span
                  key={pluginInterface}
                  className={`mcp-interface-chip${available ? ' mcp-interface-chip-on' : ''}`}
                  data-interface={pluginInterface}
                  data-available={available}
                >
                  {available ? <Check size={11} /> : <Minus size={11} />}
                  {t(`mcp.interface.${pluginInterface}`)}
                </span>
              );
            })}
          </div>
          <label className="mcp-interface-preference">
            <span>{t('mcp.preferredInterface')}</span>
            <select
              className="input"
              value={effectivePreferredInterface}
              onChange={event => handleSetPreferredInterface(
                cfg.id,
                event.target.value as PluginInterface,
              )}
              disabled={availableInterfaces.length < 2}
              data-testid="mcp-preferred-interface"
            >
              {availableInterfaces.map(pluginInterface => (
                <option key={pluginInterface} value={pluginInterface}>
                  {t(`mcp.interface.${pluginInterface}`)}
                </option>
              ))}
            </select>
          </label>
          <p className="mcp-interface-rule">
            {t('mcp.preferredInterfaceRule', t(`mcp.interface.${effectivePreferredInterface}`))}
          </p>
          {availableInterfaces.includes('cli') && <div className="mcp-cli-prerequisites">
            <h3 className="mcp-detail-section-title"><Terminal size={12} />{t('mcp.cliPrerequisites')}</h3>
            <p>{t('mcp.cliPrerequisitesHint')}</p>
            <PluginHealthBadge health={accessHealth(cfg, 'cli', accessHealthContext)} t={t} />
          </div>}
        </section>
        <section className="mcp-detail-section mcp-access-health-section" data-detail-tab="status" data-testid="mcp-access-health">
          <h3 className="mcp-detail-section-title"><RefreshCw size={12} />{t('mcp.healthByAccess')}</h3>
          <div className="mcp-access-health-list">
            {availableInterfaces.map(pluginInterface => <div className="mcp-access-health-row" key={pluginInterface} data-access={pluginInterface}>
              <span className="mcp-access-label">{t(`mcp.interface.${pluginInterface}`)}</span>
              <PluginHealthBadge health={accessHealth(cfg, pluginInterface, accessHealthContext)} t={t} />
              <TestAction
                blocked={testBlocked}
                reasonId={`mcp-test-blocked-access-${pluginInterface}`}
                reason={testBlockedReason}
                button={<Button size="sm" icon={<RefreshCw size={12} className={isProbing ? 'spin' : undefined} />} onClick={() => handleProbeConfig(cfg.id)} disabled={isProbing || testBlocked} aria-describedby={testBlocked ? `mcp-test-blocked-access-${pluginInterface}` : undefined}>
                  {t(isProbing ? 'mcp.probing' : 'mcp.runProbe')}
                </Button>}
              />
            </div>)}
          </div>
          {endpointDrifts.map(drift => <div className="mcp-registry-drift" role="status" key={`${drift.endpoint_path}-${drift.http_status}`}>
            <Info size={16} aria-hidden="true" />
            <div><strong>{t('mcp.drift.short')}</strong><p>{tp(drift.successes > 0 ? 'mcp.drift.sometimes' : 'mcp.drift.never', drift.failures, drift.endpoint_path, `HTTP ${drift.http_status}`)}</p></div>
          </div>)}
        </section>
        {/* An API-only plugin launches nothing and lists no tools: nothing to scan. */}
        {cfgServer?.transport !== 'ApiOnly' && <div data-detail-tab="status" data-testid="mcp-security-scan">
          {security
            ? <SecurityScanPanel
                report={security.report}
                {...(security.tools === undefined ? {} : { tools: security.tools })}
                scope={t('scan.scope.mcp')}
              />
            : <ScanUnavailablePanel />}
        </div>}
        <section className="mcp-detail-section mcp-probe-section" data-testid="mcp-plugin-probe" data-detail-tab="status">
          <div className="mcp-probe-heading">
            <div>
              <h3 className="mcp-detail-section-title">
                <RefreshCw size={12} /> {t('mcp.diagnostics')}
              </h3>
              <p className="mcp-probe-hint">{t('mcp.diagnosticsHint')}</p>
            </div>
            <div className="mcp-probe-actions">
              {probeResult && (
                <span
                  className={`mcp-probe-status ${probeResult.ready ? 'mcp-probe-status-ready' : 'mcp-probe-status-failed'}`}
                  data-testid="mcp-probe-status"
                >
                  {probeResult.ready ? <Check size={11} /> : <X size={11} />}
                  {t(probeResult.ready ? 'mcp.ready' : 'mcp.notReady')}
                </span>
              )}
              <TestAction
                blocked={testBlocked}
                reasonId="mcp-test-blocked-probe"
                reason={testBlockedReason}
                button={<Button
                  size="sm"
                  icon={<RefreshCw size={12} className={isProbing ? 'spin' : undefined} />}
                  onClick={() => handleProbeConfig(cfg.id)}
                  disabled={isProbing || testBlocked}
                  aria-describedby={testBlocked ? 'mcp-test-blocked-probe' : undefined}
                  data-testid="mcp-probe-button"
                >
                  {t(isProbing ? 'mcp.probing' : 'mcp.runProbe')}
                </Button>}
              />
            </div>
          </div>
          {shownChecks.length > 0 && (
            <div className="mcp-probe-checks">
              {shownChecks.map(check => {
                const labelKey = `mcp.probeCheck.${check.id}`;
                const translatedLabel = t(labelKey);
                const checkState = check.ok ? 'ready' : check.required ? 'failed' : 'optional';
                const testedAt = check.testedAt ? new Date(check.testedAt) : null;
                return (
                  <div className="mcp-probe-check" data-state={checkState} key={check.id} data-testid={`mcp-probe-check-${check.id}`}>
                    <span className="mcp-probe-check-icon">
                      {check.ok
                        ? <Check size={12} />
                        : check.required
                          ? <X size={12} />
                          : <Minus size={12} />}
                    </span>
                    <div>
                      <strong>
                        {translatedLabel === labelKey ? check.label : translatedLabel}
                        {!check.required && <small>{t('mcp.optional')}</small>}
                      </strong>
                      <span>{diagnosticLabel(t, check.code, check.missingTool, cfg.env_invalid)}</span>
                      {!check.ok && check.code === 'cli_missing' && check.missingTool && (
                        <span>{runtimeInstallHint(t, check.missingTool)}</span>
                      )}
                      {testedAt && !Number.isNaN(testedAt.getTime()) && (
                        <span>{t('mcp.lastTestAt', testedAt.toLocaleString(locale))}</span>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>
        {/* 0.8.6 (#29) — autodiscovery banner for legacy
            Custom plugins with no endpoints declared. CTA
            opens the same edit form as the header button,
            where the CustomApiAiHelper (0.8.6 Part B) is
            wired to fetch the docs_url + propose endpoints
            via KRONN:APPLY. */}
        {isLegacyCustomNoEndpoints && (
          <div className="mcp-autodiscovery-banner" data-testid="mcp-autodiscovery-banner" data-detail-tab="access">
            <Info size={14} className="mcp-autodiscovery-banner-icon" />
            <div className="mcp-autodiscovery-banner-body">
              <strong>{t('mcp.custom.autodiscoveryTitle')}</strong>
              <p>{t('mcp.custom.autodiscoveryHint')}</p>
            </div>
            <Button
              size="sm"
              className="mcp-autodiscovery-banner-cta"
              icon={<Sparkles size={12} />}
              onClick={openEditCustomPlugin}
            >
              {t('mcp.custom.autodiscoveryCta')}
            </Button>
          </div>
        )}
        <section className="mcp-detail-section mcp-credential-origin" data-detail-tab="credentials">
          <h3 className="mcp-detail-section-title"><Key size={12} />{t('mcp.credentialOrigin')}</h3>
          {availableInterfaces.map(pluginInterface => <div className="mcp-credential-origin-row" key={pluginInterface}>
            <span className="mcp-access-label">{t(`mcp.interface.${pluginInterface}`)}</span>
            <span>{t(cfg.credential_source === 'stored'
              // The catalogue asks for no key: the agent's own CLI signs in.
              ? (pluginInterface === 'mcp' && def && pluginCredentialKeys(def).length === 0
                ? 'mcp.credentialOrigin.cliOwn' : 'mcp.credentialOrigin.stored')
              : cfg.credential_source === 'cli_token'
                ? 'mcp.credentialOrigin.cliToken'
                : pluginInterface === 'cli'
                  ? 'mcp.credentialOrigin.cliOwn'
                  : 'mcp.credentialOrigin.none')}</span>
          </div>)}
        </section>
        {(() => {
          // 0.8.6 — for Custom plugins, the SPEC's config_keys is
          // the forward-looking source of truth (follows rename via
          // Edit plugin). The stored `cfg.env_keys` may still
          // carry orphan slugs from before a rename — surfacing
          // them as the editable list would re-create them on
          // save and confuse the user.  Registry plugins always
          // agree (spec = env), so this is a no-op for them.
          const isCustom = cfg.server_id.startsWith('custom-');
          // 0.8.6 unified-edit (2026-05-20) — Custom plugins
          // get a READ-ONLY env section (slugs + eye reveal,
          // no edit button). The actual editing lives in
          // "Modifier le plugin". User asked 2026-05-20 to
          // be able to SEE stored values without entering
          // edit mode ("Au pire sur la card de l'API on peut
          // toujours afficher les variables, avec le petit
          // oeil, SANS l'édition"). Registry plugins keep
          // the editable section (their only env path).
          if (isCustom) {
            if (cfg.env_keys.length === 0) return null;
            return (
              <div className="mcp-detail-section" data-detail-tab="credentials">
                <h3 className="mcp-detail-section-title">
                  <Key size={12} /> {t('mcp.envVars')}
                </h3>
                <p className="mcp-env-key-desc mb-3" style={{ fontSize: '0.85em' }}>
                  {t('mcp.custom.envViewOnlyHint')}
                </p>
                {cfg.env_keys.map(k => (
                  <div key={k} className="mcp-detail-field" data-env-invalid={isInvalidEnvKey(k) || k === cfg.env_invalid ? 'true' : undefined}>
                    <label className="mcp-detail-field-label">{shownEnvKey(k)}</label>
                    <div className="flex-row gap-3">
                      <input
                        aria-label={shownEnvKey(k)}
                        className="input mcp-input-mono flex-1"
                        value={editingEnvId === cfg.id ? (editingEnv[k] ?? '') : '••••••••'}
                        type={editingEnvId === cfg.id && visibleFields.has(k) ? 'text' : 'password'}
                        readOnly
                        onChange={() => {}}
                      />
                      <IconButton
                        size="sm"
                        label={visibleFields.has(k) ? t('mcp.hide') : t('mcp.show')}
                        icon={<Eye size={12} style={{ color: visibleFields.has(k) ? 'var(--kr-accent-ink)' : 'var(--kr-text-ghost)' }} />}
                        onClick={async () => {
                          if (editingEnvId !== cfg.id) {
                            const ok = await handleStartEditSecrets(cfg.id);
                            if (!ok) return;
                            setVisibleFields(prev => new Set(prev).add(k));
                          } else {
                            toggleFieldVisibility(k);
                          }
                        }}
                      />
                    </div>
                  </div>
                ))}
              </div>
            );
          }
          // KT-821/KT-828 — driven by the backend's `credential_source`
          // (derived from `ApiAuthKind`), not the registry's `cli` tag: a
          // `CliToken` auth (Microsoft 365, no `cli` tag; Fastly, tagged)
          // never stores an API-authenticating value, so both get the
          // "not stored, CLI-resolved" copy instead of "used by the API".
          const credentialKind = cfg.credential_source === 'cli_token' ? 'cli' : 'api';
          const displayEnvKeys = pluginCredentialKeys(def, cfg.env_keys);
          const hasAnything = displayEnvKeys.length > 0 || def?.token_help;
          // Stored keys the catalogue dropped stay listed, but no longer sign in.
          const asksKeys = (def ? pluginCredentialKeys(def) : displayEnvKeys).length > 0;
          return hasAnything ? (
          <div className="mcp-detail-section mcp-credential-fields" data-kind={credentialKind} data-detail-tab="credentials">
            <h3 className="mcp-detail-section-title">
              {credentialKind === 'cli' ? <Terminal size={12} /> : <Key size={12} />}
              {t(!asksKeys ? 'mcp.credentials.signInTitle' : credentialKind === 'cli' ? 'mcp.credentials.cliTitle' : 'mcp.credentials.apiTitle')}
              {displayEnvKeys.length > 0 && editingEnvId !== cfg.id && <IconButton size="sm" style={{ marginLeft: 4 }} label={t('mcp.editKeys')} icon={<Pencil size={11} />} onClick={() => handleStartEditSecrets(cfg.id)} />}
            </h3>
            {asksKeys && <div className="mcp-credential-explainer" data-kind={credentialKind} role="note">
              {credentialKind === 'cli' ? <Terminal size={14} /> : <Key size={14} />}
              <span>
                <strong>{t(credentialKind === 'cli' ? 'mcp.credentials.cliRecommended' : 'mcp.credentials.apiUsedByKronn')}</strong>
                <small>{t(credentialKind === 'cli' ? 'mcp.credentials.cliOptionalHint' : 'mcp.credentials.apiHint')}</small>
              </span>
            </div>}
            <PluginCredentialHelp definition={def} t={t} />
            {def?.token_url && <a href={def.token_url} target="_blank" rel="noopener noreferrer" className="mcp-secrets-token-link mb-4"><ExternalLink size={10} /> {t('mcp.getToken')}</a>}
            {displayEnvKeys.map(k => {
              const stored = cfg.env_keys.includes(k);
              const invalid = isInvalidEnvKey(k) || k === cfg.env_invalid;
              // The catalogue no longer asks for it: kept until the owner removes it.
              const unexpected = !!def && (cfg.registry_drift?.unexpected_env_keys.includes(k) ?? false);
              // A variable removed while editing leaves on save.
              if (editingEnvId === cfg.id && stored && !(k in editingEnv)) return null;
              return (
                <div key={k} className="mcp-detail-field" data-env-invalid={invalid ? 'true' : undefined}>
                  <label className="mcp-detail-field-label">
                    {shownEnvKey(k)}
                  </label>
                  <div className="flex-row gap-3">
                    <input aria-label={shownEnvKey(k)} className="input mcp-input-mono flex-1" value={editingEnvId === cfg.id ? (editingEnv[k] ?? '') : stored ? '••••••••' : ''} onChange={e => setEditingEnv(prev => ({ ...prev, [k]: e.target.value }))} type={editingEnvId === cfg.id && visibleFields.has(k) ? 'text' : 'password'} placeholder={stored ? t('mcp.value') : t('mcp.credentials.notStored')} readOnly={editingEnvId !== cfg.id} onClick={() => { if (editingEnvId !== cfg.id) handleStartEditSecrets(cfg.id); }} />
                    <IconButton size="sm" label={visibleFields.has(k) ? t('mcp.hide') : t('mcp.show')} icon={<Eye size={12} style={{ color: visibleFields.has(k) ? 'var(--kr-accent-ink)' : 'var(--kr-text-ghost)' }} />} onClick={async () => { if (editingEnvId !== cfg.id) { const ok = await handleStartEditSecrets(cfg.id); if (!ok) return; setVisibleFields(prev => new Set(prev).add(k)); } else { toggleFieldVisibility(k); } }} />
                    {(invalid || unexpected) && editingEnvId === cfg.id && <IconButton size="sm" label={t('mcp.envInvalid.remove')} icon={<Trash2 size={12} />} onClick={() => removeEnvKey(k)} data-testid="mcp-env-invalid-remove" />}
                  </div>
                </div>
              );
            })}
            {editingEnvError && editingEnvId === cfg.id && (
              <div className="mcp-env-warning" style={{ color: 'var(--kr-warning)', fontSize: '0.8rem', marginTop: 6 }}>{editingEnvError}</div>
            )}
            {editingEnvId === cfg.id && (
              <div className="flex-row gap-3 mt-4">
                {/* KT-1925 — the header's Tester is this panel's one solid action: saving keys and Cancel are neutral. */}
                <Button size="sm" icon={<Save size={12} />} onClick={() => void secretsForm.hold(handleSaveSecrets)} disabled={editingEnvLoading}>{editingEnvLoading ? t('mcp.saving') : t('mcp.save')}</Button>
                <Button size="sm" onClick={() => secretsForm.guard(() => setEditingEnvId(null))}>{t('mcp.cancel')}</Button>
              </div>
            )}
          </div>
          ) : null;
        })()}
        {/* Single reusable scope editor (KT-831) — separates Kronn-side
            visibility (Global / Général / projets) from local-CLI sync
            (host_sync), the same component used at add-time and at
            bundle-import. API-only plugins get the "no CLI sync" note
            instead of the checkbox; hybrid plugins keep the checkbox
            with a note that it only affects the MCP side. */}
        <div data-detail-tab="access">
        <PluginScopeEditor
          t={t}
          projects={projects}
          isGlobal={cfg.is_global}
          includeGeneral={cfg.include_general}
          projectIds={cfg.project_ids}
          onToggleGlobal={() => handleToggleConfigGlobal(cfg)}
          onToggleGeneral={() => void handleToggleConfigGeneral(cfg)}
          onToggleProject={(projectId, isLinked) => handleToggleConfigProject(cfg.id, projectId, isLinked)}
          supportsHostSync={supportsHostSync}
          hostSync={cfg.host_sync}
          onSetHostSync={(mode) => handleSetHostSync(cfg.id, mode)}
          {...(cfgKind === 'hybrid' ? { hostSyncNote: 'hybrid' } : {})}
          warnHostSyncRemoval
          onRepairOrphan={() => void handleToggleConfigGeneral(cfg)}
          renderProjectExtra={(projectId, isLinked) => {
            const projMcpCount = mcpOverview.configs.filter(c => c.is_global || c.project_ids.includes(projectId)).length;
            const loadClass = projMcpCount <= 5 ? 'mcp-load-ok' : projMcpCount <= 10 ? 'mcp-load-warn' : 'mcp-load-danger';
            const loadTitle = projMcpCount <= 5 ? t('mcp.mcpLoadOk') : projMcpCount <= 10 ? t('mcp.mcpLoadWarn') : t('mcp.mcpLoadDanger');
            const proj = projects.find(p => p.id === projectId);
            return (
              <>
                <span className={`mcp-load-badge ${loadClass}`} title={loadTitle} style={{ marginLeft: 4 }}>{projMcpCount}</span>
                {isLinked && proj && (() => {
                  const slug = slugify(cfg.label);
                  const isCustom = mcpOverview.customized_contexts.includes(`${slug}:${projectId}`);
                  return <IconButton size="sm" className="mcp-context-btn" label={`${t('mcp.editContext', cfg.label, proj.name)}${isCustom ? ' ' + t('mcp.customized') : ' ' + t('mcp.default')}`} icon={<FileText size={10} style={{ color: isCustom ? 'var(--kr-accent)' : 'var(--kr-text-ghost)' }} />} onClick={() => handleOpenContext(projectId, proj.name, cfg.label)} />;
                })()}
              </>
            );
          }}
        />
        {cfgServer?.api_spec && (() => {
          const policy = mcpOverview.access_policies?.find(entry => entry.server_id === cfg.server_id)?.policy ?? null;
          return <PluginAccessPolicyEditor
            key={`${cfg.server_id}:${JSON.stringify(policy)}`}
            t={t}
            serverId={cfg.server_id}
            endpoints={cfgServer.api_spec.endpoints}
            policy={policy}
            isHybrid={cfgKind === 'hybrid'}
            onSave={handleSaveAccessPolicy}
          />;
        })()}
        </div>
        <section className="mcp-detail-section mcp-advanced-section" data-detail-tab="advanced">
          <div className="mcp-advanced-block">
            <h3 className="mcp-detail-section-title"><FileText size={12} />{t('mcp.contextForAgent')}</h3>
            <p>{t('mcp.contextForAgentHint')}</p>
            <div className="mcp-advanced-actions">
              {cfg.project_ids.map(projectId => {
                const project = projects.find(item => item.id === projectId);
                return project ? <Button size="sm" key={projectId} onClick={() => handleOpenContext(projectId, project.name, cfg.label)}>{t('mcp.editContext', cfg.label, project.name)}</Button> : null;
              })}
              {cfg.project_ids.length === 0 && <span className="mcp-meta">{t('mcp.noProjectContext')}</span>}
            </div>
          </div>
          <div className="mcp-advanced-block">
            <h3 className="mcp-detail-section-title"><Download size={12} />{t('mcp.sharePlugin')}</h3>
            <div className="mcp-advanced-actions">
              <Button size="sm" icon={<Download size={12} />} onClick={() => setPortabilityMode('export')}>{t('mcp.portability.export')}</Button>
            </div>
          </div>
        </section>
        </>)}
      </div>
    </section>
  );
}

const HEALTH_TONE: Record<ReturnType<McpPageState['healthFor']>, StatusTone> = { ok: 'success', warning: 'warning', error: 'danger' };
