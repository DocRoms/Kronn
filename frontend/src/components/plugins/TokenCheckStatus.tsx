import { KeyRound, RefreshCw } from 'lucide-react';
import type { McpConfigDisplay } from '../../types/generated';
import type { PluginHealthTranslate } from './pluginHealth';
import { tokenCheckSummary } from './tokenCheckSummary';
import { Button } from '../ui/Button';
import { useT } from '../../lib/I18nContext';

/** The connection card's token line and its "Check" action (only for a
 *  connection that has a probe). */
export function TokenCheckStatus({
  cfg,
  t,
  checking,
  onCheck,
}: {
  cfg: McpConfigDisplay;
  t: PluginHealthTranslate;
  checking: boolean;
  onCheck: () => void;
}) {
  const { locale } = useT();
  const summary = tokenCheckSummary(cfg, t, locale);
  return (
    <section className="mcp-detail-section mcp-token-check" data-testid="mcp-token-check" data-detail-tab="status" data-state={summary.state}>
      <h3 className="mcp-detail-section-title"><KeyRound size={12} /> {t('mcp.tokenCheck.title')}</h3>
      <p data-testid="mcp-token-check-summary">{summary.text}</p>
      {cfg.token_check?.detail && summary.state !== 'ok' && summary.state !== 'not_checked' && summary.state !== 'never' && (
        <p className="mcp-token-refused-message">{cfg.token_check.detail}</p>
      )}
      {cfg.token_probe ? (
        <Button size="sm" icon={<RefreshCw size={12} className={checking ? 'spin' : undefined} />} onClick={onCheck} disabled={checking} data-testid="mcp-token-check-button">
          {t(checking ? 'mcp.tokenCheck.checking' : 'mcp.tokenCheck.check')}
        </Button>
      ) : (
        <small data-testid="mcp-token-check-noprobe">{t('mcp.tokenCheck.noProbe')}</small>
      )}
    </section>
  );
}
