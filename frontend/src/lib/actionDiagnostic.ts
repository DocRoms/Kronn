/** KT-2324 — the stable codes a launch refusal starts with (`code: detail`). */
const DIAGNOSTIC_CODES = ['workflow_disabled'] as const;
export type ActionDiagnosticCode = typeof DIAGNOSTIC_CODES[number];

/** The code an action's diagnostic starts with, when the UI words it itself. */
export function actionDiagnosticCode(diagnostic: string | null | undefined): ActionDiagnosticCode | null {
  const code = diagnostic?.split(':', 1)[0].trim() ?? '';
  return (DIAGNOSTIC_CODES as readonly string[]).includes(code) ? code as ActionDiagnosticCode : null;
}
