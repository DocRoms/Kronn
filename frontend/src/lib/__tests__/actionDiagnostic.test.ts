import { describe, expect, it } from 'vitest';
import { actionDiagnosticCode } from '../actionDiagnostic';

describe('actionDiagnosticCode (KT-2324)', () => {
  it('reads the stable code a disabled workflow refusal starts with', () => {
    expect(actionDiagnosticCode('workflow_disabled: this workflow is disabled; a human reviews it')).toBe('workflow_disabled');
    expect(actionDiagnosticCode('workflow_disabled')).toBe('workflow_disabled');
  });

  it('leaves any other diagnostic to be shown as written', () => {
    expect(actionDiagnosticCode('Workflow is disabled — enable it before triggering')).toBeNull();
    expect(actionDiagnosticCode('preflight_failed: missing value')).toBeNull();
    expect(actionDiagnosticCode('La cible n’existe plus ou n’est pas accessible.')).toBeNull();
    expect(actionDiagnosticCode('')).toBeNull();
    expect(actionDiagnosticCode(null)).toBeNull();
  });
});
