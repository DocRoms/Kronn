import { activity, discussions, projects } from './api';
import { ALL_AGENT_TYPES } from './constants';
import type { ActivityActionHandler } from './activity';

function required(args: Readonly<Record<string, string>>, name: string) {
  const value = args[name];
  if (!value) throw new Error('Missing activity argument ' + name);
  return value;
}

export const resumeWorker: ActivityActionHandler = args =>
  activity.resumeWorker(required(args, 'execution_id'), required(args, 'dispatch_id'));

export const resumeAgentTurn: ActivityActionHandler = args => {
  const dispatch = required(args, 'dispatch_id');
  // Dispatch ids are UUIDs. Keep the retry key stable across clicks, tabs and
  // transport retries. A subsequent refusal has its own new dispatch id.
  return discussions.retryAgentDispatch(required(args, 'discussion_id'), dispatch, dispatch);
};

const ignoreProgress = () => undefined;

export const resumeAudit: ActivityActionHandler = async args => {
  const name = required(args, 'agent');
  const agent = name === 'Custom' ? name : ALL_AGENT_TYPES.find(item => item === name);
  if (!agent) throw new Error('Unknown audit agent');
  // The checkpoint owns the kind, connection and completed steps. Keep the
  // stream alive even if the panel closes. The tracker supplies live progress.
  let failure: Error | undefined;
  await projects.fullAuditStream(required(args, 'project_id'), {
    agent, resume_run_id: required(args, 'run_id'),
  }, {
    onTemplateInstalled: ignoreProgress,
    onStepStart: ignoreProgress,
    onChunk: ignoreProgress,
    onStepDone: ignoreProgress,
    onValidationCreated: ignoreProgress,
    onDone: ignoreProgress,
    onError: message => { failure = new Error(message); },
  });
  if (failure) throw failure;
};
