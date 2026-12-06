import { useMemo } from 'react';
import { skills as skillsApi } from '../lib/api';
import type { ScanState } from '../types/generated';
import { useApi } from './useApi';

/** KT-2268 — the scan state of every skill Kronn knows, read once by a picker.
 *  Disabled, or before the answer: an empty map, so no chip is marked. */
export function useSkillScanStates(enabled: boolean): ReadonlyMap<string, ScanState> {
  const { data } = useApi(async () => (enabled ? skillsApi.securityAll() : []), [enabled]);
  return useMemo(() => new Map((data ?? []).map(status => [status.skill_id, status.report.state])), [data]);
}
