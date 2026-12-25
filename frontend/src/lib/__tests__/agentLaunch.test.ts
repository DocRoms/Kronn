import { describe, expect, it } from 'vitest';
import {
  agentLaunchBlock, agentsRefusalText, launchRefusal, parseAgentsUnavailable, quickPromptLaunchRefusal,
  configRefusalText, runFailureText, stepAgentBlocks, workflowLaunchRefusal, type AgentLaunchState,
} from '../agentLaunch';
import { ApiRequestError } from '../apiRequestError';
import { dictionaries } from '../i18n/testing';
import type { WorkflowStep } from '../../types/generated';

const t = (key: string, ...args: (string | number)[]) => `${key}(${args.join('|')})`;

const states: AgentLaunchState[] = [
  { agent_type: 'ClaudeCode', installed: true, runtime_available: false, enabled: true },
  { agent_type: 'Codex', installed: false, runtime_available: false, enabled: true },
  { agent_type: 'GeminiCli', installed: true, runtime_available: false, enabled: false },
  { agent_type: 'Vibe', installed: false, runtime_available: true, enabled: true },
  { agent_type: 'LiteLlm', installed: false, runtime_available: false, enabled: true },
];

describe('agentLaunchBlock', () => {
  it('distinguishes the native switch, a missing binary and a login the CLI will check', () => {
    const agent = { agent_type: 'GeminiCli', installed: true, runtime_available: true, enabled: true, native_enabled: true };
    expect(agentLaunchBlock('GeminiCli', [agent])).toBeNull();
    expect(agentLaunchBlock('GeminiCli', [{ ...agent, installed: false }])).toBe('not_installed');
    expect(agentLaunchBlock('GeminiCli', [{ ...agent, native_enabled: false }])).toBe('native_not_enabled');
    expect(agentLaunchBlock('GeminiCli', [{ ...agent, auth_ready: false }])).toBe('auth_required');
    const text = agentsRefusalText(t, 'agents_unavailable', {
      launch: 'discussion', agents: 'GeminiCli', native_not_enabled: 'GeminiCli', auth_required: 'GeminiCli',
    }, [agent]);
    expect(text).toContain('agentLaunch.nativeRequired(Gemini CLI) agentLaunch.authRequired(Gemini CLI)');
  });

  it('applies the server rule: installed or runnable, and enabled', () => {
    expect(agentLaunchBlock('ClaudeCode', states)).toBeNull();
    expect(agentLaunchBlock('Codex', states)).toBe('not_installed');
    expect(agentLaunchBlock('GeminiCli', states)).toBe('not_enabled');
    expect(agentLaunchBlock('Vibe', states)).toBeNull();
  });

  it('leaves to the server what needs no binary or is not detected', () => {
    expect(agentLaunchBlock('LiteLlm', states)).toBeNull();
    expect(agentLaunchBlock('Custom', states)).toBeNull();
    expect(agentLaunchBlock('Kiro', states)).toBeNull();
    expect(agentLaunchBlock('Codex', undefined)).toBeNull();
  });
});

describe('workflow launch refusal', () => {
  const error = 'agents_unavailable:' + JSON.stringify([
    { step: 'step-2', position: 2, agent: 'Codex', reviewer: false },
    { step: 'Analyse', position: 3, agent: 'GeminiCli', reviewer: true, sub_workflow: 'enfant' },
  ]);

  it('reads the coded refusal and ignores any other error', () => {
    expect(parseAgentsUnavailable(error)).toHaveLength(2);
    expect(parseAgentsUnavailable('Workflow is disabled')).toBeNull();
    expect(parseAgentsUnavailable('agents_unavailable:{oops')).toBeNull();
    expect(workflowLaunchRefusal(t, 'Workflow is disabled')).toBeNull();
  });

  it('names each step by its name or position, and why its agent cannot start', () => {
    expect(workflowLaunchRefusal(t, error, states)).toBe(
      'agentLaunch.workflowRefused('
      + 'agentLaunch.stepLine(wiz.stepPosition(2)|agentLaunch.notInstalled(Codex))'
      + ' · agentLaunch.stepLine(agentLaunch.reviewerOf(enfant › Analyse)|agentLaunch.notEnabled(Gemini CLI)))',
    );
    // Without detections the reason stays general.
    expect(workflowLaunchRefusal(t, error)).toContain('agentLaunch.unavailable(Codex)');
  });
});

describe('a launched run that failed', () => {
  it('says a reason the server is known to give in the interface language, its detail as written', () => {
    expect(runFailureText(t, 'Workflow run aborted: the pin was refused')).toBe('wf.runAborted(the pin was refused)');
    expect(runFailureText(t, 'The run failed before its first step.')).toBe('wf.runFailedBeforeFirstStep()');
  });

  it('leaves any other error to its caller', () => {
    expect(runFailureText(t, 'Network unavailable')).toBeNull();
    expect(runFailureText(t, 'workflow run aborted: lower case')).toBeNull();
  });
});

describe('quick prompt launch refusal', () => {
  const refused = (agents?: string) => new ApiRequestError(
    'Quick Prompt not launched',
    'agents_unavailable',
    { success: false, error_params: agents === undefined ? {} : { agents } },
  );

  it('names each agent the server refused, with why when the detections say', () => {
    expect(quickPromptLaunchRefusal(t, refused('Codex,GeminiCli'), states)).toBe(
      'agentLaunch.quickPromptRefused(agentLaunch.notInstalled(Codex) · agentLaunch.notEnabled(Gemini CLI))',
    );
    expect(quickPromptLaunchRefusal(t, refused('Kiro'))).toBe(
      'agentLaunch.quickPromptRefused(agentLaunch.unavailable(Kiro))',
    );
    // Without the agents, the server's own sentence.
    expect(quickPromptLaunchRefusal(t, refused())).toBe('agentLaunch.quickPromptRefused(Quick Prompt not launched)');
  });

  it('ignores any other error', () => {
    expect(quickPromptLaunchRefusal(t, new ApiRequestError('Quick prompt not found'))).toBeNull();
    expect(quickPromptLaunchRefusal(t, new Error('agents_unavailable'))).toBeNull();
  });
});

describe('coded refusal values', () => {
  it('words a stored workflow refusal from its steps, turned off as the server saw it', () => {
    const steps = JSON.stringify([{ step: 'step-1', position: 1, agent: 'ClaudeCode', reviewer: false, turned_off: true }]);
    expect(agentsRefusalText(t, 'agents_unavailable', { launch: 'workflow', agents: 'ClaudeCode', turned_off: 'ClaudeCode', steps }, states)).toBe(
      'agentLaunch.workflowRefused(agentLaunch.stepLine(wiz.stepPosition(1)|agentLaunch.notEnabled(Claude Code)))',
    );
  });

  it('words a discussion refused for its agents', () => {
    const error = new ApiRequestError('Discussion not created', 'agents_unavailable', {
      success: false, error_params: { launch: 'discussion', agents: 'Kiro,Codex', turned_off: 'Kiro' },
    });
    expect(launchRefusal(t, error, states)).toBe(
      'agentLaunch.discussionRefused(agentLaunch.notEnabled(Kiro) · agentLaunch.notInstalled(Codex))',
    );
  });

  it('ignores any other code or values', () => {
    expect(agentsRefusalText(t, 'isolated_base_unresolved', { agents: 'Kiro' })).toBeNull();
    expect(agentsRefusalText(t, 'agents_unavailable', {})).toBeNull();
    expect(agentsRefusalText(t, null, null)).toBeNull();
    expect(launchRefusal(t, new Error('agents_unavailable'))).toBeNull();
  });
});

describe('stepAgentBlocks', () => {
  const step = (patch: Partial<WorkflowStep>) => ({ name: 'step', agent: 'ClaudeCode', ...patch }) as WorkflowStep;

  it('flags an Agent step, its reviewer, and a batch through its Quick Prompt', () => {
    const blocks = stepAgentBlocks([
      step({ agent: 'Codex' }),
      step({ multi_agent_review: { reviewer_agent: 'GeminiCli', debate_prompt: '', max_rounds: 1 } as WorkflowStep['multi_agent_review'] }),
      step({ step_type: { type: 'BatchQuickPrompt' } as WorkflowStep['step_type'], batch_quick_prompt_id: 'qp-codex' }),
      step({ quick_prompt_id: 'qp-claude', agent: 'Codex' }),
      step({ agent: 'Codex', agent_settings: { connection_id: 'conn-1' } as WorkflowStep['agent_settings'] }),
      step({ step_type: { type: 'JsonData' } as WorkflowStep['step_type'], agent: 'Codex' }),
      step({ quick_prompt_id: 'qp-not-loaded', agent: 'Codex' }),
    ], [
      { id: 'qp-codex', agent: 'Codex', connection_id: null },
      { id: 'qp-claude', agent: 'ClaudeCode', connection_id: null },
    ], states);
    expect(blocks).toEqual([
      { index: 0, agent: 'Codex', reviewer: false, block: 'not_installed' },
      { index: 1, agent: 'GeminiCli', reviewer: true, block: 'not_enabled' },
      { index: 2, agent: 'Codex', reviewer: false, block: 'not_installed' },
    ]);
  });
});

// KT-2339 — a launch refused because a SubWorkflow foreach runs in no worktree.
describe('workflow configuration refusal', () => {
  it('names the step in the interface language, whatever the step is called', () => {
    const params = { step: 'review {0}\n}' };
    expect(configRefusalText(t, 'sub_workflow_foreach_needs_worktree', params)).toBe('refusal.subWorkflowForeachNeedsWorktree(review {0}\n})');
    expect(configRefusalText(t, 'sub_workflow_foreach_needs_project', params)).toBe('refusal.subWorkflowForeachNeedsProject(review {0}\n})');
  });

  it('names the step and the disabled sub-workflow', () => {
    expect(configRefusalText(t, 'sub_workflow_child_disabled', { step: 'review_each', child: 'Revue', child_id: 'c1' }))
      .toBe('refusal.subWorkflowChildDisabled(review_each|Revue)');
  });

  // KT-1516 — a launch refused at the workflow's limit of simultaneous runs.
  it('words a concurrency refusal with its counts, its key and the run holding the slot', () => {
    expect(configRefusalText(t, 'concurrency_limit_reached', { active: '1', max: '1', run: '5d917cf0' }))
      .toBe('refusal.concurrencyLimitReached(1|1) refusal.concurrencyLimitHeldBy(5d917cf0)');
    expect(configRefusalText(t, 'concurrency_limit_reached', { active: '2', max: '2', key: 'EW-1' }))
      .toBe('refusal.concurrencyLimitReachedForKey(2|2|EW-1)');
    expect(configRefusalText(t, 'concurrency_limit_reached', { active: '1' })).toBeNull();
  });

  it('reads as the French card shows it', () => {
    const fr: Record<string, string> = dictionaries.fr;
    const frT = (key: string, ...args: (string | number)[]) =>
      args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), fr[key] ?? key);
    expect(configRefusalText(frT, 'concurrency_limit_reached', { active: '1', max: '1', run: '5d917cf0' })).toBe(
      'Non lancé : ce workflow a déjà atteint son nombre de runs simultanés (1/1). Aucun run n’a été créé ; '
        + 'relancez-le une fois le run en cours terminé. Run en cours : 5d917cf0.',
    );
  });

  it('leaves any other code, or a code without its values, to the other readers', () => {
    expect(configRefusalText(t, 'agents_unavailable', { step: 'x' })).toBeNull();
    expect(configRefusalText(t, 'sub_workflow_foreach_needs_worktree', {})).toBeNull();
    expect(configRefusalText(t, 'sub_workflow_child_disabled', { step: 'x' })).toBeNull();
    expect(configRefusalText(t, null, null)).toBeNull();
  });
});
