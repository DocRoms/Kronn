import type { LivePageActionTrustRefusal } from '../types/generated';
import { ApiRequestError } from './apiRequestError';

type T = (key: string, ...args: (string | number)[]) => string;

/** KT-1516 — a launch refused at its workflow's limit of simultaneous runs. */
export const CONCURRENCY_LIMIT_REACHED = 'concurrency_limit_reached';

/** An action's state chip. A launch refused at its workflow's run limit was
 *  never started: no preparation failed (KT-1516). */
export function actionStateLabel(t: T, action: { state: string; diagnostic_code?: string | null }): string {
  return action.state === 'preflight_failed' && action.diagnostic_code === CONCURRENCY_LIMIT_REACHED
    ? t('disc.action.state.notStarted')
    : t(`disc.action.state.${action.state}`);
}

/** KT-1516 — a launch whose result the server could not read back: its run may
 *  exist, so nothing relaunches it on its own. */
export function isLaunchOutcomeUnknown(cause: unknown): boolean {
  return cause instanceof ApiRequestError && cause.code === 'launch_outcome_unknown';
}

/** KT-2324 — the stable codes a launch refusal starts with (`code: detail`). */
const DIAGNOSTIC_CODES = ['workflow_disabled'] as const;
export type ActionDiagnosticCode = typeof DIAGNOSTIC_CODES[number];

/** The code an action's diagnostic starts with, when the UI words it itself. */
export function actionDiagnosticCode(diagnostic: string | null | undefined): ActionDiagnosticCode | null {
  const code = diagnostic?.split(':', 1)[0].trim() ?? '';
  return (DIAGNOSTIC_CODES as readonly string[]).includes(code) ? code as ActionDiagnosticCode : null;
}

const TRUST_REFUSAL = /trusted launch refused: ([a-z_]+)/;

/** Why the server did not launch without a card; `null` for any other error. */
export function trustRefusal(cause: unknown): LivePageActionTrustRefusal | null {
  const code = TRUST_REFUSAL.exec(cause instanceof Error ? cause.message : String(cause))?.[1];
  return (code ?? null) as LivePageActionTrustRefusal | null;
}
