import { ShieldAlert, ShieldQuestion } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import type { ScanState } from '../../types/generated';

/** KT-2268 — the scan state on a skill chip. Nothing for « no signal »: the
 *  scan looks for known signals, so finding none is never shown as safe. */
export function SkillScanMark({ state }: { state: ScanState | undefined }) {
  const { t } = useT();
  if (!state || state === 'no_signal') return null;
  const Icon = state === 'unscanned' ? ShieldQuestion : ShieldAlert;
  const label = t(`scan.state.${state}`);
  return (
    <span className="skill-scan-mark" data-state={state} data-testid="skill-scan-mark" role="img" aria-label={label} title={label}>
      <Icon size={10} aria-hidden="true" />
    </span>
  );
}
