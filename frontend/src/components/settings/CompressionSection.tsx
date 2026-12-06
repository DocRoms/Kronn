import { useState, useEffect, useMemo, useRef } from 'react';
import { Leaf, ExternalLink, Loader2, Info, X, Square, ChevronDown, ChevronUp, ArrowUpCircle, Copy } from 'lucide-react';
import { rtk as rtkApi, agents as agentsApi } from '../../lib/api';
import type { AgentDetection, RtkVersionInfo } from '../../types/generated';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import type { ToastFn } from '../../hooks/useToast';
import { RTK_APPLICABLE } from '../../lib/constants';
import { ContextHelp } from '../ContextHelp';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { useT } from '../../lib/I18nContext';
import { usePlural } from './usePlural';

interface CompressionSectionProps {
  agents: AgentDetection[];
  /** Called after a successful `activate` so the parent can refetch agents
   *  and see the `rtk_hook_configured` flags flip to true. */
  onActivated?: () => void;
  /** Optional — when provided, activation errors surface as a toast
   *  instead of a silent console.warn. */
  toast?: ToastFn;
  /** Agents whose launches keep the machine's personal configuration out
   *  (Settings > Workers): their hook is written but does not run, so it does
   *  not count as configured. */
  ignoredAgents?: ReadonlySet<string>;
  t: (key: string, ...args: (string | number)[]) => string;
}

// RTK_APPLICABLE now lives in lib/constants.ts (shared with the new-discussion
// "no RTK" cost warning). Mirrors `rtk_flag_for` in backend/src/api/rtk.rs.

const RTK_GITHUB_URL = 'https://github.com/rtk-ai/rtk';
const RTK_INSTALL_CMD = 'curl -fsSL https://raw.githubusercontent.com/rtk-ai/rtk/main/install.sh | sh';

function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(0)}k`;
  return `${n}`;
}

export function CompressionSection({ agents, onActivated, toast, ignoredAgents, t }: CompressionSectionProps) {
  const { locale } = useT();
  const tp = usePlural(t);
  const [activating, setActivating] = useState(false);
  const [showInstallModal, setShowInstallModal] = useState(false);
  const [showDetails, setShowDetails] = useState(false);
  const [savings, setSavings] = useState<{
    total: number;
    ratio: number;
    samples: number;
    available: boolean;
  } | null>(null);
  // Freshness pill — only renders when the backend has both an installed
  // and a latest-known version AND the comparator (in Rust) says the
  // installed is older. We don't recompute it client-side to keep the
  // single source of truth on the backend (see `core::versions`).
  const [versionInfo, setVersionInfo] = useState<RtkVersionInfo | null>(null);
  const [checkingVersions, setCheckingVersions] = useState(false);
  const [versionRequestFailed, setVersionRequestFailed] = useState(false);
  const versionRequestId = useRef(0);
  const [showUpdateModal, setShowUpdateModal] = useState(false);

  // Any installed RTK-applicable agent => binary either detected or not.
  // We only trust `rtk_available` from an installed agent because the flag
  // is populated by `find_binary` during detection; a non-detected agent
  // row may have `rtk_available: false` simply because detection skipped.
  const rtkBinaryAvailable = agents.some(a => a.rtk_available);

  const { applicable, configured, ignored } = useMemo(() => {
    const app = agents.filter(a =>
      RTK_APPLICABLE.has(a.agent_type) && (a.installed || a.runtime_available),
    );
    const hooked = app.filter(a => a.rtk_hook_configured);
    // A hook the launches ignore is written but does not run: not configured.
    const ign = hooked.filter(a => ignoredAgents?.has(a.agent_type)).length;
    return { applicable: app.length, configured: hooked.length - ign, ignored: ign };
  }, [agents, ignoredAgents]);

  const remaining = applicable - configured;
  const allConfigured = applicable > 0 && remaining === 0;
  const noneConfigured = configured === 0;
  // What "enable" can still change: an ignored hook is already written.
  const activatable = remaining - ignored;

  // Fetch savings once; only refresh on explicit activation so we don't
  // poll `rtk gain` on every re-render of a large agent list.
  useEffect(() => {
    let cancelled = false;
    if (!rtkBinaryAvailable) return;
    rtkApi.savings().then(s => {
      if (!cancelled) setSavings({
        total: s.total_tokens_saved,
        ratio: s.ratio_percent,
        samples: s.sample_count,
        available: s.available,
      });
    }).catch(() => {
      if (!cancelled) setSavings({ total: 0, ratio: 0, samples: 0, available: false });
    });
    return () => { cancelled = true; };
  }, [rtkBinaryAvailable, configured]);

  // ccUsage discovery is independent of whether RTK itself is installed.
  // A late mount-time response cannot overwrite an explicit recheck result.
  useEffect(() => {
    let cancelled = false;
    const requestId = ++versionRequestId.current;
    rtkApi.version().then(v => {
      if (cancelled || versionRequestId.current !== requestId) return;
      setVersionInfo(v);
      setVersionRequestFailed(false);
    }).catch(() => {
      if (!cancelled && versionRequestId.current === requestId) setVersionRequestFailed(true);
    });
    return () => { cancelled = true; };
  }, [rtkBinaryAvailable, configured]);

  const recheckVersions = useAsyncGuard(async () => {
    const requestId = ++versionRequestId.current;
    setCheckingVersions(true);
    try {
      await agentsApi.versionCheck();
      const next = await rtkApi.version();
      if (versionRequestId.current === requestId) {
        setVersionInfo(next);
        setVersionRequestFailed(false);
      }
      onActivated?.();
    } catch {
      if (versionRequestId.current === requestId) setVersionRequestFailed(true);
      toast?.(t('config.releaseCheckRequestFailed'), 'error');
    } finally {
      setCheckingVersions(false);
    }
  });

  const visibleSavings = rtkBinaryAvailable ? savings : null;
  const visibleVersionInfo = versionInfo;

  const handleActivate = async () => {
    setActivating(true);
    try {
      // Target ONLY the agents that aren't already wired. Pre-fix the
      // button always sent the full applicable list, including the
      // already-configured ones — `rtk init -g` is a no-op for them
      // but the backend's success aggregation hid per-agent failures
      // for the ONE agent the user actually expected to flip. User
      // report 2026-05-10: clicking "Enable on the 1 remaining" did
      // strictly nothing (TD-20260510-rtk-last-agent-button). Now we
      // send the unconfigured agents only AND surface per-agent
      // results so a silent-no-op becomes visible.
      const targetAgents = agents
        .filter(a =>
          RTK_APPLICABLE.has(a.agent_type)
          && (a.installed || a.runtime_available)
          && !a.rtk_hook_configured,
        )
        .map(a => a.agent_type);
      if (targetAgents.length === 0) {
        toast?.(t('config.rtk.activateNoTarget'), 'info');
        return;
      }
      const res = await rtkApi.activate(targetAgents);
      // Backend returns `success: false` when `rtk init -g` exits non-zero.
      // The human-facing title stays short; full stderr ships in `copyable`
      // so the user can paste it to their tech colleague without screen-
      // shotting. `persistent` defaults to true for errors.
      if (!res.success) {
        const stderr = (res.stderr || res.stdout || '').trim();
        toast?.(t('config.rtk.activateError'), 'error', {
          copyable: stderr || undefined,
        });
        console.warn('RTK activate non-zero exit:', res);
      } else {
        // Per-agent breakdown — surface partial failures even when the
        // aggregate `success: true`. Pre-fix, a single agent failing
        // silently inside an otherwise-OK call showed a green toast and
        // the user didn't know why their CTA "did nothing".
        // Defensive `?? []` for older backends that don't yet return
        // the per_agent array (and for unit-test mocks that omit it).
        const failed = (res.per_agent ?? []).filter(a => !a.success);
        if (failed.length > 0) {
          const detail = failed
            .map(a => `${a.agent_type}: ${(a.stderr || a.stdout || '').trim() || '(no output)'}`)
            .join('\n\n');
          toast?.(tp('config.rtk.activatePartial', targetAgents.length, failed.length), 'warning', {
            copyable: detail,
          });
          console.warn('RTK activate per-agent failures:', failed);
        } else {
          toast?.(t('config.rtk.activateSuccess'), 'success');
        }
      }
    } catch (e) {
      toast?.(t('config.rtk.activateError'), 'error', {
        copyable: String(e),
      });
      console.warn('RTK activate failed:', e);
    } finally {
      setActivating(false);
      // Defer the parent refetch slightly to let RTK's filesystem
      // writes flush — without this, the `agentsApi.detect()` re-run
      // would race the AGENTS.md / settings.json writes and the badge
      // would stick on its old state until the next manual refetch.
      // Always fires (even on error) so the user sees the post-attempt
      // state, never a stale snapshot.
      setTimeout(() => onActivated?.(), 200);
    }
  };

  const handleDeactivate = async () => {
    setActivating(true);
    try {
      // Only target agents that are currently configured — sending
      // `--uninstall` to a never-wired agent is a no-op + extra noise
      // in the toast. We're conservative on purpose.
      const configuredAgents = agents
        .filter(a => RTK_APPLICABLE.has(a.agent_type) && a.rtk_hook_configured)
        .map(a => a.agent_type);
      if (configuredAgents.length === 0) return;
      const res = await rtkApi.deactivate(configuredAgents);
      if (!res.success) {
        const stderr = (res.stderr || res.stdout || '').trim();
        toast?.(t('config.rtk.deactivateError'), 'error', {
          copyable: stderr || undefined,
        });
        console.warn('RTK deactivate non-zero exit:', res);
      } else {
        toast?.(t('config.rtk.deactivateSuccess'), 'success');
      }
    } catch (e) {
      toast?.(t('config.rtk.deactivateError'), 'error', {
        copyable: String(e),
      });
      console.warn('RTK deactivate failed:', e);
    } finally {
      setActivating(false);
      // Same FS-flush deferral as `handleActivate`.
      setTimeout(() => onActivated?.(), 200);
    }
  };

  // When no RTK-applicable agent is installed, the section has nothing to
  // act on. Hide entirely to keep Maria's Config page clean.
  if (applicable === 0) return null;

  // Visual state derives from `allConfigured` (green, unobtrusive) vs any
  // other case (amber, call-to-action). We ask Intl to format the counter.
  const stateClass = allConfigured ? 'set-compression-state-ok' : 'set-compression-state-attn';

  return (
    <>
      <div className={`set-compression ${stateClass}`}>
        <div className="set-compression-head">
          <div className="set-compression-icon">
            <Leaf size={16} />
          </div>
          <div className="flex-1">
            <div className="flex-row gap-2" style={{ alignItems: 'center' }}>
              <span className="font-semibold text-base">{t('config.rtk.title')}</span>
              <ContextHelp title={t('config.rtk.sobrietyTitle')}>
                <p>{t('config.rtk.sobrietyBody')}</p>
              </ContextHelp>
              {/* Freshness pill — only shown when the backend confirms
               *  installed < latest_known under lenient semver. Click
               *  opens a small modal with a copyable upgrade command
               *  (RTK install.sh is idempotent — re-runs upgrade). */}
              {rtkBinaryAvailable && visibleVersionInfo?.update_available && visibleVersionInfo.installed && (
                <button
                  type="button"
                  className="set-compression-update-pill"
                  onClick={() => setShowUpdateModal(true)}
                  aria-label={t('config.rtk.updateAvailableAria', visibleVersionInfo.installed, visibleVersionInfo.latest_known ?? '?')}
                  title={t('config.rtk.updateAvailableTitle', visibleVersionInfo.installed, visibleVersionInfo.latest_known ?? '?')}
                >
                  <ArrowUpCircle size={10} />
                  <span>{t('config.rtk.updateAvailable', visibleVersionInfo.latest_known ?? '?')}</span>
                </button>
              )}
            </div>
            <p className="set-compression-explainer">{t('config.rtk.explainer')}</p>
            {visibleVersionInfo && (
              <div className="set-compression-explainer">
                <span>{t('config.rtkVersion', visibleVersionInfo.installed ?? t('config.versionUnknown'), visibleVersionInfo.latest_known ?? t('config.versionUnknown'))}</span>
                {visibleVersionInfo.check_error && <p role="status">{t('config.releaseCheckFailed', visibleVersionInfo.check_error)}</p>}
                <p>{visibleVersionInfo.checked_at ? t('config.releaseCheckedAt', visibleVersionInfo.checked_at) : t('config.releaseNotChecked')}</p>
              </div>
            )}
            {visibleVersionInfo?.ccusage && (
              <div className="set-compression-explainer">
                <span>{t('config.ccusageVersion', visibleVersionInfo.ccusage.installed ?? t('config.versionUnknown'), visibleVersionInfo.ccusage.latest ?? t('config.versionUnknown'))}</span>
                {visibleVersionInfo.ccusage.update_available ? ` · ${t('config.updateAvailable')}` : ''}
                {visibleVersionInfo.ccusage.check_error && <p role="status">{t('config.releaseCheckFailed', visibleVersionInfo.ccusage.check_error)}</p>}
                <p>{visibleVersionInfo.ccusage.checked_at ? t('config.releaseCheckedAt', visibleVersionInfo.ccusage.checked_at) : t('config.releaseNotChecked')}</p>
              </div>
            )}
            {versionRequestFailed && <p role="status">{t('config.releaseCheckRequestFailed')}</p>}
            {/* Default size, not sm: the release-versions spec holds this
                control to a 30 px target (KT-1925 review). */}
            <Button disabled={checkingVersions} onClick={() => void recheckVersions()} icon={checkingVersions ? <Loader2 size={12} className="spin" /> : undefined}>
              {t('config.recheckVersions')}
            </Button>
          </div>
        </div>

        <div className="set-compression-status">
          <span className="set-compression-dot" aria-hidden="true" />
          <span className="set-compression-status-text">
            {allConfigured
              ? t('config.rtk.stateAll')
              : noneConfigured
                ? t('config.rtk.stateNone')
                : tp('config.rtk.statePartial', applicable, configured)}
          </span>
          {visibleSavings?.available && visibleSavings.total > 0 && (
            <>
              <span className="set-compression-savings">
                · {t('config.rtk.savings', formatTokens(visibleSavings.total))}
              </span>
              <button
                type="button"
                className="set-compression-details-toggle"
                onClick={() => setShowDetails(v => !v)}
                aria-expanded={showDetails}
              >
                {t('config.rtk.detailsToggle')}
                {showDetails ? <ChevronUp size={10} /> : <ChevronDown size={10} />}
              </button>
            </>
          )}
        </div>

        {showDetails && visibleSavings?.available && (
          <div className="set-compression-details">
            <div className="set-compression-stat">
              <div className="set-compression-stat-label">{t('config.rtk.statTokens')}</div>
              <div className="set-compression-stat-value">{formatTokens(visibleSavings.total)}</div>
            </div>
            <div className="set-compression-stat">
              <div className="set-compression-stat-label">{t('config.rtk.statRatio')}</div>
              <div className="set-compression-stat-value">{visibleSavings.ratio.toFixed(0)}%</div>
            </div>
            <div className="set-compression-stat">
              <div className="set-compression-stat-label">{t('config.rtk.statSamples')}</div>
              <div className="set-compression-stat-value">{visibleSavings.samples.toLocaleString(locale)}</div>
            </div>
          </div>
        )}

        {ignored > 0 && (
          <div className="set-compression-warning">
            <Info size={12} />
            <span>{t('config.rtk.badgeIgnoredHint')}</span>
          </div>
        )}

        {!rtkBinaryAvailable && (
          <div className="set-compression-warning">
            <Info size={12} />
            <span>{t('config.rtk.notInstalled')}</span>
          </div>
        )}

        <div className="set-compression-actions">
          {!allConfigured && (activatable > 0 || !rtkBinaryAvailable) && (
            rtkBinaryAvailable ? (
              <Button
                variant="primary"
                size="sm"
                onClick={handleActivate}
                disabled={activating}
                icon={activating ? <Loader2 className="spin" /> : <Square style={{ fill: 'currentColor' }} />}
              >
                {activating
                  ? t('config.rtk.activating')
                  : configured + ignored === 0
                    ? t('config.rtk.activateAll')
                    : t('config.rtk.activateRemaining', activatable)}
              </Button>
            ) : (
              <Button
                variant="primary"
                size="sm"
                onClick={() => setShowInstallModal(true)}
              >
                {t('config.rtk.installCta')}
              </Button>
            )
          )}
          {/* Deactivate button — visible whenever at least one agent has
              an RTK hook wired. Lets the user back out without manually
              editing settings.json / AGENTS.md / shell rc. */}
          {rtkBinaryAvailable && configured + ignored > 0 && (
            // KT-1925 — deactivating loses nothing (activate brings the hooks back): neutral.
            <Button
              size="sm"
              onClick={handleDeactivate}
              disabled={activating}
              title={t('config.rtk.deactivateHint')}
            >
              {t('config.rtk.deactivate', configured + ignored)}
            </Button>
          )}

          <span className="set-compression-attrib">
            {t('config.rtk.poweredBy')}{' '}
            <a
              href={RTK_GITHUB_URL}
              target="_blank"
              rel="noreferrer"
              className="set-compression-link"
            >
              RTK <ExternalLink size={10} />
            </a>
            {' '}({t('config.rtk.openSource')})
          </span>
        </div>
      </div>

      {showUpdateModal && visibleVersionInfo && (
        <div className="dash-modal-overlay" onClick={() => setShowUpdateModal(false)}>
          <div
            className="dash-modal set-compression-modal"
            onClick={e => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-labelledby="rtk-update-title"
            onKeyDown={e => { if (e.key === 'Escape') setShowUpdateModal(false); }}
          >
            <div className="dash-modal-header">
              <h3 id="rtk-update-title" className="dash-modal-title">
                {t('config.rtk.updateModalTitle')}
              </h3>
              <IconButton onClick={() => setShowUpdateModal(false)} label={t('common.close')} icon={<X size={16} />} />
            </div>
            <div className="set-compression-modal-body">
              <p>
                {t('config.rtk.updateModalBody',
                  visibleVersionInfo.installed ?? '?',
                  visibleVersionInfo.latest_known ?? '?')}
              </p>
              <div className="set-compression-install-label">{t('config.rtk.installCommand')}</div>
              <pre className="set-compression-install-cmd">{visibleVersionInfo.update_command}</pre>
              <Button
                variant="ghost"
                size="sm"
                icon={<Copy size={12} />}
                onClick={() => navigator.clipboard.writeText(visibleVersionInfo.update_command).catch(() => {})}
              >
                {t('common.copy')}
              </Button>
            </div>
          </div>
        </div>
      )}

      {showInstallModal && (
        <div className="dash-modal-overlay" onClick={() => setShowInstallModal(false)}>
          <div
            className="dash-modal set-compression-modal"
            onClick={e => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-labelledby="rtk-install-title"
            onKeyDown={e => { if (e.key === 'Escape') setShowInstallModal(false); }}
          >
            <div className="dash-modal-header">
              <h3 id="rtk-install-title" className="dash-modal-title">
                {t('config.rtk.installCta')}
              </h3>
              <IconButton onClick={() => setShowInstallModal(false)} label={t('common.close')} icon={<X size={16} />} />
            </div>
            <div className="set-compression-modal-body">
              <p>{t('config.rtk.installHelp')}</p>
              <div className="set-compression-install-label">{t('config.rtk.installCommand')}</div>
              <pre className="set-compression-install-cmd">{RTK_INSTALL_CMD}</pre>
              <div className="set-compression-modal-links">
                <a href={RTK_GITHUB_URL} target="_blank" rel="noreferrer" className="set-compression-link">
                  {t('config.rtk.viewOnGithub')} <ExternalLink size={10} />
                </a>
                <a href={`${RTK_GITHUB_URL}#readme`} target="_blank" rel="noreferrer" className="set-compression-link">
                  {t('config.rtk.viewDocs')} <ExternalLink size={10} />
                </a>
              </div>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
