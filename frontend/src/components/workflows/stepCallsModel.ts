import type { StepType, WorkflowStep } from '../../types/generated';

/** Whether a step type calls a model on every run (an agent, a decision
 *  model, a batch of prompts, delegated subtasks). A Record, so a new step
 *  type does not compile until it is classified here. */
const CALLS_MODEL: Record<StepType['type'], boolean> = {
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

/** A step with no type is a legacy Agent step. */
export function stepCallsModel(step: Pick<WorkflowStep, 'step_type'>): boolean {
  return CALLS_MODEL[step.step_type?.type ?? 'Agent'];
}
