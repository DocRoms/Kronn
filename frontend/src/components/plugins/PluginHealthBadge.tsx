import { AlertTriangle, Check, X } from 'lucide-react';
import { diagnosticLabel, healthStateLabel } from './pluginHealth';
import type { PluginAccessHealth, PluginHealthTranslate } from './pluginHealth';
import { useT } from '../../lib/I18nContext';

export function PluginHealthBadge({
  health,
  t,
  compact = false,
}: {
  health: PluginAccessHealth;
  t: PluginHealthTranslate;
  compact?: boolean;
}) {
  const { locale } = useT();
  if (health.code === 'launch_unapproved') {
    return <span className="mcp-access-health" data-state={health.state} data-testid="mcp-launch-unapproved-health">
      <span className="mcp-access-health-state"><AlertTriangle size={11} />{t('mcp.launchApproval.title')}</span>
      {!compact && <span className="mcp-access-health-diagnostic">{t('mcp.launchApproval.notLoaded')}</span>}
    </span>;
  }
  // KT-2355 — no test can run it: the variable to correct is the whole story.
  if (health.code === 'env_invalid') {
    return <span className="mcp-access-health" data-state={health.state} data-testid="mcp-env-invalid-health">
      <span className="mcp-access-health-state"><X size={11} />{t('mcp.envInvalid.status')}</span>
      {!compact && <span className="mcp-access-health-diagnostic">{diagnosticLabel(t, health.code, null, health.envKey)}</span>}
    </span>;
  }
  const Icon = health.state === 'ok' ? Check : health.state === 'error' ? X : AlertTriangle;
  const testedAt = health.testedAt ? new Date(health.testedAt) : null;
  const testedLabel = testedAt && !Number.isNaN(testedAt.getTime())
    ? testedAt.toLocaleString(locale)
    : t('mcp.neverTested');
  return <span className="mcp-access-health" data-state={health.state}>
    <span className="mcp-access-health-state"><Icon size={11} />{healthStateLabel(t, health.state)}</span>
    {!compact && <>
      <span className="mcp-access-health-diagnostic">{diagnosticLabel(t, health.code, health.missingTool)}</span>
      <time dateTime={health.testedAt ?? undefined}>{t('mcp.lastTestAt', testedLabel)}</time>
    </>}
  </span>;
}
