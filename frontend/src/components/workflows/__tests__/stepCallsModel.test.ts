// KT-2195 — a step that calls a model is never counted as deterministic.
import { describe, expect, it } from 'vitest';
import type { StepType } from '../../../types/generated';
import { stepCallsModel } from '../stepCallsModel';

// A Record, so a step type added to the backend fails to compile here too.
const EXPECTED: Record<StepType['type'], boolean> = {
  Agent: true,
  BatchQuickPrompt: true,
  DelegateSubtasks: true,
  Decide: true,
  ApiCall: false,
  BatchApiCall: false,
  Notify: false,
  Gate: false,
  Exec: false,
  JsonData: false,
  CollectApiData: false,
  TransformData: false,
  PublishPageData: false,
  TaskBoard: false,
  SubWorkflow: false,
  TriggerWorkflow: false,
};

describe('stepCallsModel', () => {
  it.each(Object.entries(EXPECTED))('%s calls a model: %s', (type, callsModel) => {
    expect(stepCallsModel({ step_type: { type } as StepType })).toBe(callsModel);
  });

  it('reads a step with no type as a legacy Agent step', () => {
    expect(stepCallsModel({ step_type: undefined as unknown as StepType })).toBe(true);
  });
});
