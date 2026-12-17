import { describe, it, expect } from 'vitest';
import { gateDefaultTarget, gateTargetsAfterStepChange, gateTargetsAfterToggle, toggleGateTarget, withGateDefault } from '../workflowUiUtils';

describe('gate request-changes targets editor helpers', () => {
  it('ticking an extra target lists the default first', () => {
    expect(toggleGateTarget('recette', [], 'develop', true)).toEqual(['recette', 'develop']);
  });

  it('unticking the last extra target falls back to the single field', () => {
    expect(toggleGateTarget('recette', ['recette', 'develop'], 'develop', false)).toEqual([]);
  });

  it('without a default target the extras are the whole list', () => {
    expect(toggleGateTarget(null, [], 'develop', true)).toEqual(['develop']);
  });

  it('the implicit default (the step before the gate) stays first once a list is saved', () => {
    const fallback = gateDefaultTarget(undefined, null, 'recette');
    expect(fallback).toBe('recette');
    expect(toggleGateTarget(fallback, [], 'develop', true)).toEqual(['recette', 'develop']);
    expect(withGateDefault(gateDefaultTarget(undefined, null, 'recette'), gateDefaultTarget(undefined, 'develop', 'recette'), ['recette', 'lint']))
      .toEqual(['develop', 'lint']);
  });

  it('a gate with nothing before it has no implicit default', () => {
    expect(gateDefaultTarget(undefined, null, undefined)).toBeNull();
  });

  it('a saved list keeps its head as the default when its extra choices are edited', () => {
    // The server offers the head of the saved list first, ahead of the legacy
    // field and of the step before the gate: the editor reads the same default.
    const saved = ['develop', 'lint'];
    const head = gateDefaultTarget(saved, null, 'recette');
    expect(head).toBe('develop');
    const ticked = toggleGateTarget(head, saved, 'qa', true);
    expect(ticked).toEqual(['develop', 'lint', 'qa']);
    expect(gateDefaultTarget(ticked, null, 'recette')).toBe('develop');
    const unticked = toggleGateTarget(gateDefaultTarget(ticked, null, 'recette'), ticked, 'lint', false);
    expect(unticked).toEqual(['develop', 'qa']);
  });

  it('unticking the last extra of a list-only gate keeps its default in the single field', () => {
    // A Gate saved as `develop, lint` with no single field, `recette` before it.
    const after = gateTargetsAfterToggle(['develop', 'lint'], null, 'recette', 'lint', false);
    expect(after).toEqual({ gate_request_changes_targets: [], gate_request_changes_target: 'develop' });
    expect(gateDefaultTarget(after.gate_request_changes_targets, after.gate_request_changes_target, 'recette')).toBe('develop');
  });

  it('unticking the last extra over a different single field keeps the list head', () => {
    const after = gateTargetsAfterToggle(['develop', 'lint'], 'qa', 'recette', 'lint', false);
    expect(after.gate_request_changes_target).toBe('develop');
  });

  it('an implicit previous-step default stays implicit once the list empties', () => {
    const after = gateTargetsAfterToggle(['recette', 'lint'], null, 'recette', 'lint', false);
    expect(after).toEqual({ gate_request_changes_targets: [], gate_request_changes_target: null });
  });

  it('a renamed or removed step follows into the Gate targets', () => {
    const gate = { gate_request_changes_targets: ['recette', 'develop', 'lint'], gate_request_changes_target: 'recette' };
    expect(gateTargetsAfterStepChange(gate, 'develop', 'dev').gate_request_changes_targets).toEqual(['recette', 'dev', 'lint']);
    expect(gateTargetsAfterStepChange(gate, 'recette', 'qa')).toEqual({ gate_request_changes_targets: ['qa', 'develop', 'lint'], gate_request_changes_target: 'qa' });
    expect(gateTargetsAfterStepChange(gate, 'lint', null).gate_request_changes_targets).toEqual(['recette', 'develop']);
    const pair = { gate_request_changes_targets: ['recette', 'develop'], gate_request_changes_target: null };
    expect(gateTargetsAfterStepChange(pair, 'develop', null)).toEqual({ gate_request_changes_targets: [], gate_request_changes_target: 'recette' });
    const untouched = { gate_request_changes_targets: ['recette', 'develop'], gate_request_changes_target: null };
    expect(gateTargetsAfterStepChange(untouched, 'other', 'x')).toBe(untouched);
  });

  it('changing the default re-heads the list without duplicating it', () => {
    expect(withGateDefault('recette', 'develop', ['recette', 'develop', 'lint']))
      .toEqual(['develop', 'lint']);
    expect(withGateDefault('recette', null, ['recette'])).toEqual([]);
  });
});
