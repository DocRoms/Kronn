import { Fragment, useState, useEffect, useRef, useCallback } from 'react';
import { setup as setupApi, agents as agentsApi, projects as projectsApi, config as configApi } from '../lib/api';
import type { SetupStatus, AgentDetection, DetectedRepo } from '../types/generated';
import { useT } from '../lib/I18nContext';
import { isStrongDeclined } from '../lib/strongConfirm';
import { ApiRequestError } from '../lib/apiRequestError';
import { isLocalizedRefusal, localizedRefusal, projectLocationRefusal, settingsRefusal } from '../lib/userError';
import { AgentInstallRefusal } from '../components/AgentInstallRefusal';
import {
  Cpu, FolderSearch, Scan, ChevronRight, Check, ClipboardList, Download, Loader2, RefreshCw,
  GitBranch, FolderOpen, Eye, Copy, ShieldAlert,
} from 'lucide-react';
import { KronnMark } from '../components/KronnMark';
import { Button } from '../components/ui/Button';
import { FolderPicker } from '../components/setup/FolderPicker';
import { AccessLevelControl } from '../components/AccessLevel';
import { isNativeAgent, supportsAccessLevel } from '../lib/agentFullAccess';
import { agentSetupStage, isUsable } from '../lib/constants';
import { agentsSettingsPath, settingsSectionPath } from '../lib/serverReason';
import './SetupWizard.css';

interface Props {
  initialStatus: SetupStatus | null;
  onComplete: () => void;
  /** Backend runs in the Docker container → installs land in the container,
   *  not on the host. We disable the Install button and point to the host-side
   *  `kronn` CLI instead. Default false (native/Tauri). */
  inDocker?: boolean;
}

/** Runnable with nothing here to start: a server answering elsewhere, such as an
 *  Ollama on another machine (KT-2336). An npx runtime names its command. */
const servedElsewhere = (agent: AgentDetection) =>
  !agent.installed && agent.runtime_available && !agent.fallback_command?.length;

export function SetupWizard({ initialStatus, onComplete, inDocker = false }: Props) {
  const { t, tp } = useT();

  const STEPS = [
    { id: 'agents', label: t('setup.step.agents'), icon: Cpu },
    { id: 'access', label: t('setup.step.access'), icon: ShieldAlert },
    { id: 'repos', label: t('setup.step.repos'), icon: FolderSearch },
    { id: 'done', label: t('setup.step.done'), icon: ClipboardList },
  ] as const;
  const [step, setStep] = useState(0);
  const [agents, setAgents] = useState<AgentDetection[]>(initialStatus?.agents_detected ?? []);
  const [repos, setRepos] = useState<DetectedRepo[]>(initialStatus?.repos_detected ?? []);
  const [scanning, setScanning] = useState(false);
  const [installing, setInstalling] = useState<string | null>(null);
  const [detecting, setDetecting] = useState(true);
  const [completing, setCompleting] = useState(false);
  const completingRef = useRef(false);
  const [completeError, setCompleteError] = useState<string | ApiRequestError | null>(null);
  const scannedRef = useRef(false);
  const [pathRead, setPathRead] = useState<'pending' | 'ready' | 'failed'>('pending');
  const [readAttempt, setReadAttempt] = useState(0);
  const pendingEdit = useRef<((saved: string[]) => void) | null>(null);
  const [error, setError] = useState<string | ApiRequestError | null>(null);
  const [showManualPath, setShowManualPath] = useState(true);
  const [showHidden, setShowHidden] = useState(false);
  const [paths, setPaths] = useState<string[]>(() =>
    initialStatus?.default_scan_path ? [initialStatus.default_scan_path] : []
  );
  const [newPath, setNewPath] = useState('');
  const [picking, setPicking] = useState(false);
  // Retain scanned paths to explain empty results and missing mounts.
  const [explored, setExplored] = useState<string[]>(
    initialStatus?.scan_paths_explored ?? []
  );

  // KT-2337 — an agent counts once it can run: a connection without its key does not.
  const installedCount = agents.filter(isUsable).length;
  // KT-2337 — the agents this machine has first; the ones to install after, under their own heading.
  const orderedAgents = (['ready', 'finish', 'install'] as const)
    .flatMap(state => agents.filter(agent => agentSetupStage(agent) === state));
  const visibleRepos = repos.filter(r => !r.hidden);
  const hiddenRepos = repos.filter(r => r.hidden);
  const displayRepos = showHidden ? repos : visibleRepos;
  const accessAgents = agents.filter(a =>
    (a.installed || a.runtime_available) && a.enabled && supportsAccessLevel(a.agent_type));
  const nativeAgents = accessAgents.filter(a => isNativeAgent(a.agent_type));

  const refreshAgents = useCallback(async () => {
    setDetecting(true);
    try {
      const detected = await agentsApi.detect();
      setAgents(detected);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('setup.detectionFailed'));
    } finally {
      setDetecting(false);
    }
  }, [t]);

  useEffect(() => {
    let active = true;
    agentsApi.detect()
      .then(detected => {
        if (active) setAgents(detected);
      })
      .catch(error => {
        if (active) {
          setError(error instanceof Error ? error.message : t('setup.detectionFailed'));
        }
      })
      .finally(() => {
        if (active) setDetecting(false);
      });
    return () => { active = false; };
  }, [t]);

  // KT-2331 — after a reload mid-wizard, the paths it saved, not the default: the
  // boot status may come from the cache, older than them.
  useEffect(() => {
    let active = true;
    configApi.getScanPaths()
      .then(saved => {
        if (!active) return;
        setPathRead('ready');
        const edit = pendingEdit.current;
        pendingEdit.current = null;
        if (edit) {
          edit(saved);
        } else if (saved.length > 0) {
          setPaths(saved);
          setExplored(saved);
          // A live scan already uses these folders. Only discard cached results.
          if (!scannedRef.current) setRepos([]);
        }
      })
      .catch(() => {
        if (!active) return;
        setPathRead('failed');
        if (pendingEdit.current) setScanning(false);
      });
    return () => { active = false; };
  }, [readAttempt]);

  const handleInstallAgent = async (agent: AgentDetection) => {
    setInstalling(agent.name);
    setError(null);
    try {
      await agentsApi.install(agent.agent_type);
      await refreshAgents();
    } catch (e) {
      // KT-2332: a closed code dialog is no failure; a missing prerequisite is worded here.
      if (isStrongDeclined(e)) return;
      if (e instanceof ApiRequestError && isLocalizedRefusal(e)) setError(e);
      else setError(e instanceof Error ? localizedRefusal(e, t) : t('setup.installFailed'));
    } finally {
      setInstalling(null);
    }
  };

  // KT-2166 — the access step shows even with no agent yet, so the option is known.
  const handleAfterAgents = async () => {
    setStep(1);
  };

  const handleGoToRepos = async () => {
    setStep(2);
    if (repos.length === 0 || pathRead !== 'ready') {
      await handleScan();
    }
  };

  const handleScan = async (extraPaths?: string[]) => {
    scannedRef.current = true;
    setScanning(true);
    setError(null);
    try {
      const saving = extraPaths !== undefined;
      if (saving) {
        await setupApi.setScanPaths({ paths: extraPaths });
      }
      // KT-2331 — the scan of « Détecter les dépôts »: it walks the saved paths,
      // with no time limit that would empty the list.
      const found = extraPaths?.length === 0 ? [] : await projectsApi.scan();
      setRepos(found);
      if (saving) setExplored(extraPaths);
      if (found.length === 0 && !showManualPath) {
        setShowManualPath(true);
      }
    } catch (e) {
      setRepos([]);
      setError(settingsRefusal(e, t, e instanceof Error ? e.message : t('setup.scanFailed')));
    } finally {
      setScanning(false);
    }
  };

  // KT-2691 — a scan reads the server's folders, but a write replaces the whole
  // list. Defer the first edit until we know that list. The scan lock keeps a
  // second edit from overtaking it, including while a failed read is retried.
  const editPaths = (change: (current: string[]) => string[]) => {
    if (scanning || pathRead === 'failed') return;
    const apply = (current: string[]) => {
      const updated = change(current);
      setPaths(updated);
      void handleScan(updated);
    };
    if (pathRead === 'ready') apply(paths);
    else {
      setScanning(true);
      pendingEdit.current = saved => apply(saved.length ? saved : paths);
    }
  };

  const handleRescan = () => editPaths(current => current);

  const handleAddPath = () => {
    if (newPath && !scanning && pathRead !== 'failed') {
      editPaths(current => Array.from(new Set([...current, newPath])));
      setNewPath('');
    }
  };

  const handleRemovePath = (path: string) => {
    editPaths(current => current.filter(folder => folder !== path));
  };

  const handlePicked = (chosen: string[]) => {
    setPicking(false);
    editPaths(current => Array.from(new Set([...current, ...chosen])));
  };

  const retryPaths = () => {
    setPathRead('pending');
    if (pendingEdit.current) setScanning(true);
    setReadAttempt(attempt => attempt + 1);
  };

  const pathsDisabled = scanning || pathRead === 'failed';

  const handleComplete = async () => {
    // Race-free guard. The Complete button calls `projectsApi.create`
    // for each detected repo — a fast double-click would fire the loop
    // twice in parallel and create duplicate projects (the backend
    // rejects only on the SAME path, but the request order matters).
    if (completingRef.current || pathRead !== 'ready') return;
    completingRef.current = true;
    setCompleting(true);
    setCompleteError(null);
    try {
      if (paths.length > 0) {
        await setupApi.setScanPaths({ paths });
      }
      // A retry can follow a partial import, even one whose response was lost.
      const registered = new Set(completeError && visibleRepos.length > 0
        ? (await projectsApi.list()).map(project => project.path)
        : []);
      for (const repo of visibleRepos) {
        if (repo.has_project || registered.has(repo.path)) continue;
        try {
          await projectsApi.create(repo);
          registered.add(repo.path);
        } catch (e) {
          throw new Error(`${repo.name} — ${projectLocationRefusal(e, t)}`, { cause: e });
        }
      }
      await setupApi.complete();
    } catch (e) {
      // KT-2331 — setup is not complete: say so on this step, which retries.
      setCompleteError(e instanceof ApiRequestError && isLocalizedRefusal(e)
        ? e
        : e instanceof Error ? e.message : String(e));
      setCompleting(false);
      completingRef.current = false;
      return;
    }
    onComplete();
  };

  return (
    <div className="setup-container">
      <div className="setup-card">
        {/* Header */}
        <div className="setup-header">
          <div className="setup-logo"><KronnMark size={40} /></div>
          <h1 className="setup-title">Kronn</h1>
          <p className="setup-subtitle">{t('setup.subtitle')}</p>
        </div>

        {initialStatus?.config_set_aside && (
          <div className="setup-error" role="alert" data-testid="setup-config-set-aside">
            {initialStatus.config_set_aside}
          </div>
        )}

        {/* Step indicator */}
        <div className="setup-steps">
          {STEPS.map((s, i) => {
            const Icon = s.icon;
            const active = i === step;
            const done = i < step;
            return (
              <div key={s.id} className="setup-step-item" data-active={active} data-done={done}>
                <div className="setup-step-icon">
                  {done ? <Check size={14} /> : <Icon size={14} />}
                </div>
                <span className="setup-step-label">{s.label}</span>
                {i < STEPS.length - 1 && <ChevronRight size={14} className="setup-step-separator" />}
              </div>
            );
          })}
        </div>

        {error && (
          <div className="setup-error">
            {typeof error === 'string' ? error : <AgentInstallRefusal error={error} t={t} />}
            <button onClick={() => setError(null)} className="setup-error-close">&times;</button>
          </div>
        )}

        <div className="setup-content">
          {/* ── STEP 0: Agents ── */}
          {step === 0 && (
            <div>
              <div className="flex-between">
                <h2 className="setup-h2">{t('setup.aiAgents')}</h2>
                <button className="btn btn-icon btn-secondary" onClick={refreshAgents} disabled={detecting} title={t('setup.refresh')} aria-label={t('setup.refresh')}>
                  <RefreshCw size={14} style={detecting ? { animation: 'spin 1s linear infinite' } : undefined} />
                </button>
              </div>

              <div className="setup-perimeter-note" role="note">
                <strong>{t('setup.repoPerimeterTitle')}</strong>
                <p>{t('setup.repoPerimeterDesc', t('setup.step.repos'))}</p>
                {paths.length > 0 && (
                  <div className="setup-perimeter-paths">
                    {paths.map(path => <code key={path}>{path}</code>)}
                  </div>
                )}
              </div>
              {detecting && agents.length === 0 ? (
                <>
                  <div className="setup-detecting-banner">
                    <Loader2 size={16} style={{ animation: 'spin 1s linear infinite' }} />
                    <div>
                      <p className="setup-desc mb-0">{t('setup.detecting')}</p>
                      <p className="setup-detecting-hint">{t('setup.detectingHint')}</p>
                    </div>
                  </div>
                  <div className="setup-agent-list">
                    {[1,2,3,4,5,6].map(i => (
                      <div key={i} className="setup-agent-row setup-skeleton">
                        <div className="dot dot-off" />
                        <div className="flex-1"><div className="setup-skeleton-bar" /></div>
                      </div>
                    ))}
                  </div>
                </>
              ) : (
                <>
              <p className="setup-desc">
                {installedCount > 0
                  ? tp('setup.agentsDetected', installedCount)
                  : t('setup.noAgentDetected')}
              </p>

              {inDocker && (
                <div className="setup-docker-warning" role="note">
                  ⚠️ {t('setup.dockerInstallNote')}
                </div>
              )}

              <div className="setup-agent-list">
                {orderedAgents.map((agent, index) => (
                  <Fragment key={agent.name}>
                  {agentSetupStage(agent) === 'install' && (index === 0 || agentSetupStage(orderedAgents[index - 1]) !== 'install') && (
                    <p className="setup-agent-group" data-testid="setup-agents-to-install">{t('config.agentsToInstallTitle')}</p>
                  )}
                  <div className="setup-agent-row" data-agent-type={agent.agent_type} data-disabled={agent.installed && !agent.enabled}>
                    <div className={`dot ${
                      agentSetupStage(agent) === 'install'
                        ? 'dot-off'
                        : agentSetupStage(agent) === 'finish'
                          ? (agent.enabled ? 'dot-warn' : 'dot-off')
                          : (agent.enabled ? 'dot-on' : 'dot-off')
                    }`} data-testid={`setup-agent-dot-${agent.agent_type}`} />
                    <div className="flex-1">
                      <div className="flex-row gap-4">
                        <span className="setup-agent-name">{agent.name}</span>
                        <span className="setup-badge-origin">{agent.origin}</span>
                        {agent.host_managed && agent.host_label && (
                          <span className="setup-badge-host">{agent.host_label}</span>
                        )}
                      </div>
                      {agent.installed ? (
                        <div className="setup-agent-meta">
                          {agent.version && <code className="code">v{agent.version}</code>}
                          {agent.latest_version && agent.latest_version !== agent.version && (
                            <span className="setup-badge-update">&#x2B06; {agent.latest_version}</span>
                          )}
                        </div>
                      ) : agent.runtime_available ? (
                        <div className="setup-agent-meta">
                          <span style={{ color: 'var(--kr-success)' }}>{t('setup.runtimeOk')}</span>
                          <span className="text-ghost text-xs"> — {t(servedElsewhere(agent) ? 'setup.viaServer' : 'setup.viaNpx')}</span>
                        </div>
                      ) : (
                        <div className="setup-agent-meta">
                          <code className="code">{agent.install_command}</code>
                        </div>
                      )}
                      {/* Not installed: the install command is its status, not a sign-in to finish. */}
                      {agent.auth_ready === false && agent.enabled && (agent.installed || agent.runtime_available) && (
                        <div className="setup-auth-warning" role="note">
                          <span>
                            <strong>{t('config.agentAuthRequired')}</strong>
                            {' — '}
                            {agent.auth_reason === 'api_key_missing'
                              ? t('config.extApi.keyRequired')
                              : t('config.agentAuthRequiredHint')}
                          </span>
                          {agent.auth_setup_command && (
                            <button
                              type="button"
                              className="setup-auth-command"
                              onClick={() => navigator.clipboard
                                .writeText(agent.auth_setup_command ?? '')
                                .catch(() => {})}
                            >
                              <Copy size={11} aria-hidden="true" />
                              <code>{agent.auth_setup_command}</code>
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                    <div className="flex-row gap-3">
                      {/* Enable/disable only for an agent actually installed
                          in the container. An npx-only agent is NOT installed,
                          so it gets the Install button below (with its
                          "runtime OK — via npx" hint kept) rather than being
                          shown as "Activé". */}
                      {agent.installed && (
                        <button
                          className="setup-toggle-btn"
                          data-on={agent.enabled}
                          onClick={async () => {
                            try {
                              // Optimistic toggle — update local state immediately, no rescan
                              setAgents(prev => prev.map(a =>
                                a.agent_type === agent.agent_type ? { ...a, enabled: !a.enabled } : a
                              ));
                              await agentsApi.toggle(agent.agent_type);
                            } catch {
                              // Revert on error
                              setAgents(prev => prev.map(a =>
                                a.agent_type === agent.agent_type ? { ...a, enabled: !a.enabled } : a
                              ));
                            }
                          }}
                        >
                          {agent.enabled ? t('setup.enabled') : t('setup.disabled')}
                        </button>
                      )}
                      {!agent.installed && !servedElsewhere(agent) && (
                        <button
                          className="btn btn-accent btn-sm"
                          onClick={() => handleInstallAgent(agent)}
                          disabled={installing !== null || inDocker}
                          title={inDocker ? t('setup.dockerInstallTooltip', agent.install_command ?? '') : undefined}
                        >
                          {installing === agent.name ? (
                            <><Loader2 size={14} style={{ animation: 'spin 1s linear infinite' }} /> ...</>
                          ) : (
                            <><Download size={14} /> {t('setup.install')}</>
                          )}
                        </button>
                      )}
                    </div>
                  </div>
                  </Fragment>
                ))}
              </div>

              <Button variant="primary" size="lg" className="setup-btn-primary" onClick={handleAfterAgents}>
                {installedCount > 0
                  ? <>{t('setup.continue')} <ChevronRight size={16} /></>
                  : <>{t('setup.skip')} <ChevronRight size={16} /></>}
              </Button>
                </>
              )}
            </div>
          )}

          {/* ── STEP 1: Access ── */}
          {step === 1 && (
            <div>
              <h2 className="setup-h2">{t('setup.accessTitle')}</h2>
              <p className="setup-desc">{t('setup.accessIntro', settingsSectionPath(t, 'settings-trust'))}</p>
              {accessAgents.length === 0 && (
                <p className="setup-desc" data-testid="setup-access-no-agents">{t('setup.accessNoAgents')}</p>
              )}
              {/* KT-2103 — the default level only, with the one access control:
                  the confirmation, and the code only when an authenticator is enrolled. */}
              <div className="setup-access-default" data-testid="setup-access-default">
                <AccessLevelControl target={{ scope: 'instance' }} showAgents={accessAgents.length > 0} />
              </div>
              {nativeAgents.length > 0 && (
                <p className="setup-desc" data-testid="setup-access-native">
                  {t('setup.accessNative', nativeAgents.map(agent => agent.name).join(', '), agentsSettingsPath(t))}
                </p>
              )}
              <p className="setup-desc">{t('setup.accessDefaultOff')}</p>
              <Button variant="primary" size="lg" className="setup-btn-primary" onClick={handleGoToRepos}>
                {t('setup.continue')} <ChevronRight size={16} />
              </Button>
            </div>
          )}

          {/* ── STEP 2: Repos ── */}
          {step === 2 && (
            <div>
              <div className="flex-between">
                <h2 className="setup-h2">{t('setup.detectedRepos')}</h2>
                <button className="btn btn-icon btn-secondary" onClick={handleRescan} disabled={pathsDisabled} title={t('setup.rescan')}>
                  <RefreshCw size={14} style={scanning ? { animation: 'spin 1s linear infinite' } : undefined} />
                </button>
              </div>

              {pathRead === 'failed' && (
                <div className="setup-error" role="alert">
                  {t('setup.pathsReadFailed')}
                  <button className="btn btn-secondary" disabled={scanning} onClick={retryPaths}>
                    {t('setup.retry')}
                  </button>
                </div>
              )}

              {scanning ? (
                <div className="text-center py-8">
                  <Loader2 size={28} className="text-accent" style={{ animation: 'spin 1s linear infinite' }} />
                  <p className="setup-desc mt-6">{t('setup.scanningRepos')}</p>
                </div>
              ) : displayRepos.length > 0 ? (
                <>
                  <p className="setup-desc">
                    {tp('setup.reposFound', visibleRepos.length)}
                    {hiddenRepos.length > 0 && !showHidden && (
                      <span className="text-faint"> {tp('setup.hiddenRepos', hiddenRepos.length)}</span>
                    )}
                  </p>
                  <div className="setup-repo-list">
                    {displayRepos.map((repo) => (
                      <div key={repo.path} className="setup-repo-row" style={repo.hidden ? { opacity: 0.5 } : undefined}>
                        <GitBranch size={14} className="text-dim flex-shrink-0" />
                        <div className="flex-1">
                          <div className="flex-row gap-3">
                            <span className="setup-repo-name">{repo.name}</span>
                            {repo.hidden && <span className="setup-badge-hidden">{t('setup.hidden')}</span>}
                          </div>
                          <div className="setup-repo-meta">
                            <span>{repo.branch}</span>
                            {repo.ai_configs.length > 0 && (
                              <span className="setup-badge-ai-config">
                                {tp('setup.aiConfigCount', repo.ai_configs.length)}
                              </span>
                            )}
                          </div>
                        </div>
                      </div>
                    ))}
                  </div>
                  <div className="flex-row gap-6 mt-4">
                    {hiddenRepos.length > 0 && (
                      <button className="btn btn-ghost btn-sm" onClick={() => setShowHidden(!showHidden)}>
                        <Eye size={12} /> {tp('setup.hiddenReposToggle', hiddenRepos.length, showHidden ? t('setup.hide') : t('setup.show'))}
                      </button>
                    )}
                    {!showManualPath && (
                      <button className="btn btn-ghost btn-sm" onClick={() => setShowManualPath(true)}>
                        <FolderOpen size={12} /> {t('setup.addPath')}
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <div className="text-center py-8">
                  <FolderSearch size={32} className="text-ghost mb-6" />
                  <p className="setup-desc">{t('setup.noRepoFound')}</p>
                  <p className="setup-desc text-faint">
                    {explored.length > 0
                      ? t('setup.pathsExplored', explored.join(', '))
                      : t('setup.pathsExploredNone')}
                  </p>
                </div>
              )}

              {showManualPath && (
                <div className="mt-8">
                  <div className="flex-row gap-4 mb-4">
                    <input
                      className="input mono flex-1"
                      placeholder="~/work, ~/projects, ..."
                      value={newPath}
                      onChange={(e) => setNewPath(e.target.value)}
                      onKeyDown={(e) => { if (e.key === 'Enter') handleAddPath(); }}
                    />
                    <button className="btn btn-secondary" disabled={pathsDisabled} onClick={() => setPicking(true)}>
                      <FolderOpen size={14} /> {t('setup.browse')}
                    </button>
                    <button className="btn btn-secondary" disabled={pathsDisabled} onClick={handleAddPath}>
                      <Scan size={14} /> {t('setup.scan')}
                    </button>
                  </div>
                  {paths.length > 0 && (
                    <div className="setup-path-list">
                      {paths.map((p, i) => (
                        <div key={i} className="setup-path-row">
                          <code className="code">{p}</code>
                          <button className="btn btn-ghost btn-icon" disabled={pathsDisabled} onClick={() => handleRemovePath(p)}>&times;</button>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {picking && (
                <FolderPicker
                  selected={paths}
                  onConfirm={handlePicked}
                  onClose={() => setPicking(false)}
                />
              )}

              <Button variant="primary" size="lg" className="setup-btn-primary" disabled={scanning || pathRead !== 'ready'} onClick={() => setStep(3)}>
                {visibleRepos.length > 0
                  ? <>{t('setup.continue')} <ChevronRight size={16} /></>
                  : <>{t('setup.skip')} <ChevronRight size={16} /></>}
              </Button>
            </div>
          )}

          {/* ── STEP 3: Done ── */}
          {step === 3 && (
            <div className="text-center py-8">
              {completing ? (
                <>
                  <Loader2 size={32} className="setup-completing-spinner" style={{ animation: 'spin 1s linear infinite' }} />
                  <h2 className="setup-h2">{t('setup.preparingDashboard')}</h2>
                  <div className="setup-completing-steps">
                    <p className="setup-completing-step">{t('setup.completingStep1')}</p>
                    <p className="setup-completing-step">{t('setup.completingStep2')}</p>
                    <p className="setup-completing-step">{t('setup.completingStep3')}</p>
                  </div>
                </>
              ) : (
                <>
                  <h2 className="setup-h2">{t('setup.configDone')}</h2>
                  <p className="setup-desc">
                    {t('setup.summary', tp('setup.summaryAgents', installedCount), tp('setup.summaryRepos', visibleRepos.length))}
                  </p>
                  {completeError && (
                    <div className="setup-error" role="alert" data-testid="setup-complete-error">
                      {typeof completeError === 'string'
                        ? t('setup.completeFailed', completeError)
                        : localizedRefusal(completeError, t)}
                    </div>
                  )}
                  {completeError && (
                    <Button variant="neutral" onClick={() => setStep(2)}>{t('setup.back')}</Button>
                  )}
                  <Button variant="primary" size="lg" className="setup-btn-primary" onClick={handleComplete}>
                    {completeError ? t('setup.retry') : t('setup.goToDashboard')} <ChevronRight size={16} />
                  </Button>
                </>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
