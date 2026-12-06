import type { ScanState } from '../../types/generated';
import type { StatusTone } from '../ui/statusTones';

/** KT-2257 — no state is green: the scan looks for known signals, so finding
 *  none proves nothing. */
export const SCAN_TONE: Record<ScanState, StatusTone> = {
  blocked: 'danger',
  flagged: 'warning',
  no_signal: 'neutral',
  unscanned: 'neutral',
};
